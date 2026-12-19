use std::ffi::{c_char, c_int, c_void};
use std::path::PathBuf;
use std::process::Command;

unsafe extern "C" {
    fn ode_decoder_time_add(a: i64, b: i64, result: *mut i64) -> c_int;
    fn ode_decoder_time_subtract(a: i64, b: i64, result: *mut i64) -> c_int;
    fn ode_decoder_time_rescale(
        value: i64,
        from_num: c_int,
        from_den: c_int,
        to_num: c_int,
        to_den: c_int,
        result: *mut i64,
    ) -> c_int;
    fn ode_decoder_open(path: *const c_char, error: *mut c_char, error_len: c_int) -> *mut c_void;
    fn ode_decoder_read(decoder: *mut c_void, samples: *mut f32, frames: c_int) -> c_int;
    fn ode_decoder_seek(decoder: *mut c_void, position_ms: i64) -> i64;
    fn ode_decoder_close(decoder: *mut c_void);
}

#[test]
fn actual_native_timestamp_arithmetic_rejects_extreme_offsets_and_rescaling() {
    let mut value = 0;
    unsafe {
        assert_eq!(ode_decoder_time_add(i64::MAX, 1, &mut value), -1);
        assert_eq!(ode_decoder_time_add(i64::MIN, -1, &mut value), -1);
        assert_eq!(ode_decoder_time_subtract(i64::MAX, -1, &mut value), -1);
        assert_eq!(ode_decoder_time_subtract(i64::MIN, 1, &mut value), -1);
        assert_eq!(ode_decoder_time_subtract(i64::MAX, i64::MIN, &mut value), -1);
        assert_eq!(ode_decoder_time_subtract(i64::MIN, i64::MAX, &mut value), -1);
        assert_eq!(ode_decoder_time_add(i64::MAX - 48_000, 48_000, &mut value), 0);
        assert_eq!(value, i64::MAX);
        assert_eq!(ode_decoder_time_subtract(i64::MIN + 48_000, 48_000, &mut value), 0);
        assert_eq!(value, i64::MIN);
        assert_eq!(ode_decoder_time_rescale(i64::MAX, 1, 1, 1, 48_000, &mut value), -1);
        assert_eq!(ode_decoder_time_rescale(i64::MIN, 1, 48_000, 1, 1000, &mut value), -1);
        assert_eq!(ode_decoder_time_rescale(100, 1, 0, 1, 48_000, &mut value), -1);
        assert_eq!(ode_decoder_time_rescale(100, 1, 1, -1, 48_000, &mut value), -1);
        assert_eq!(ode_decoder_time_rescale(1_800_000, 1, 1000, 1, 48_000, &mut value), 0);
        assert_eq!(value, 86_400_000);
        assert_eq!(ode_decoder_time_rescale(-48_000, 1, 48_000, 1, 1000, &mut value), 0);
        assert_eq!(value, -1000);
    }
}

fn directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "ode-audio-contract-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    path
}

fn crc(bytes: &[u8]) -> u32 {
    let mut value = 0u32;
    for byte in bytes {
        value ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            value = if value & 0x80000000 != 0 {
                (value << 1) ^ 0x04c11db7
            } else {
                value << 1
            };
        }
    }
    value
}

fn page(sequence: u32, granule: i64, flags: u8, packets: &[&[u8]]) -> Vec<u8> {
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    page.extend_from_slice(&granule.to_le_bytes());
    page.extend_from_slice(&0x0deu32.to_le_bytes());
    page.extend_from_slice(&sequence.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes());
    page.push(packets.len() as u8);
    page.extend(packets.iter().map(|packet| packet.len() as u8));
    for packet in packets {
        page.extend_from_slice(packet);
    }
    let checksum = crc(&page);
    page[22..26].copy_from_slice(&checksum.to_le_bytes());
    page
}

/// Real native Opus packets: the standard 20 ms DTX silence packet. Ogg page
/// checksums and sequence numbers are valid; dishonest granules are intentional.
#[derive(Clone, Copy)]
enum DurationMetadata {
    Known,
    False,
    Unknown,
}

fn opus(seconds: u32, duration: DurationMetadata) -> Vec<u8> {
    let mut header = b"OpusHead".to_vec();
    header.extend_from_slice(&[1, 1, 0, 0]);
    header.extend_from_slice(&48_000u32.to_le_bytes());
    header.extend_from_slice(&[0, 0, 0]);
    let tags = b"OpusTags\0\0\0\0\0\0\0\0";
    let silence = [0xf8, 0xff, 0xfe];
    let packets = [&silence[..]; 50];
    let mut data = page(0, 0, 2, &[&header]);
    data.extend(page(1, 0, 0, &[tags]));
    for second in 0..seconds {
        let position = match duration {
            DurationMetadata::Known => i64::from(second + 1) * 48_000,
            DurationMetadata::False => 48_000,
            DurationMetadata::Unknown => 0,
        };
        data.extend(page(
            second + 2,
            position,
            if second + 1 == seconds && !matches!(duration, DurationMetadata::Unknown) {
                4
            } else {
                0
            },
            &packets,
        ));
    }
    data
}

#[test]
fn real_opus_lying_granules_cannot_bypass_incremental_decoded_work_ceiling() {
    let directory = directory();
    let path = directory.join("lying-duration.ogg");
    std::fs::write(&path, opus(1803, DurationMetadata::False)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_ode-audio"))
        .args(["--input", path.to_str().unwrap(), "--probe"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(directory).unwrap();
    assert!(!result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
    let event: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(event["event"], "error");
    assert_eq!(event["message"], "decoded audio work exceeds limit");
}

#[test]
fn unknown_duration_opus_decodes_incrementally_and_cannot_bypass_work_ceiling() {
    let directory = directory();
    for seconds in [1, 1803] {
        let path = directory.join(format!("unknown-{seconds}.ogg"));
        // Complete valid Opus packets in an unfinished Ogg stream without final
        // duration granules or EOS. This exercises real native unknown duration,
        // rather than replacing metadata with a mocked decoder result.
        std::fs::write(&path, opus(seconds, DurationMetadata::Unknown)).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_ode-audio"))
            .args(["--input", path.to_str().unwrap(), "--probe"])
            .output()
            .unwrap();
        let event: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        if seconds == 1 {
            assert!(result.status.success());
            assert!(event["duration_ms"].is_null());
            assert_eq!(event["decoded_frames"], 48_000);
        } else {
            assert!(!result.status.success());
            assert_eq!(event["message"], "decoded audio work exceeds limit");
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn native_eof_seek_restart_decodes_real_opus_again() {
    let directory = directory();
    let path = directory.join("restart.ogg");
    std::fs::write(&path, opus(2, DurationMetadata::Known)).unwrap();
    let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    let mut error = [0 as c_char; 256];
    let decoder =
        unsafe { ode_decoder_open(path.as_ptr(), error.as_mut_ptr(), error.len() as c_int) };
    assert!(!decoder.is_null());
    let mut samples = vec![0.0f32; 8192];
    let mut counts = Vec::new();
    for pass in 0..2 {
        if pass == 1 {
            assert_eq!(unsafe { ode_decoder_seek(decoder, 0) }, 0);
        }
        let mut count = 0;
        loop {
            let read = unsafe { ode_decoder_read(decoder, samples.as_mut_ptr(), 4096) };
            assert!(read >= 0);
            if read == 0 {
                break;
            }
            count += read;
        }
        counts.push(count);
    }
    unsafe {
        ode_decoder_close(decoder);
    }
    std::fs::remove_dir_all(directory).unwrap();
    assert_eq!(counts, [96_000, 96_000]);
}
