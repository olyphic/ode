use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;

unsafe extern "C" {
    fn ode_decoder_open(path: *const c_char, error: *mut c_char, error_len: c_int) -> *mut c_void;
    fn ode_decoder_close(decoder: *mut c_void);
    fn ode_decoder_duration_ms(decoder: *const c_void) -> i64;
    fn ode_decoder_read(decoder: *mut c_void, samples: *mut f32, frames: c_int) -> c_int;
    fn ode_decoder_seek(decoder: *mut c_void, milliseconds: i64) -> i64;
    fn ode_decoder_error(decoder: *const c_void) -> *const c_char;
}

pub struct Decoder(*mut c_void);

impl Decoder {
    pub fn open(path: &Path) -> Result<Self, String> {
        let path = path.to_str().ok_or("audio input path is not UTF-8")?;
        let path = CString::new(path).map_err(|_| "audio input path contains NUL")?;
        let mut error = [0 as c_char; 256];
        // Native code takes no ownership of the path and bounds the error buffer.
        let decoder =
            unsafe { ode_decoder_open(path.as_ptr(), error.as_mut_ptr(), error.len() as c_int) };
        if decoder.is_null() {
            let error = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
            return Err(if error.is_empty() {
                "audio decoder allocation failed".into()
            } else {
                error.into_owned()
            });
        }
        Ok(Self(decoder))
    }

    pub fn duration_ms(&self) -> Option<u64> {
        let duration = unsafe { ode_decoder_duration_ms(self.0) };
        (duration >= 0).then_some(duration as u64)
    }

    pub fn read(&mut self, output: &mut [f32]) -> Result<usize, String> {
        assert!(output.len().is_multiple_of(2));
        assert!(output.len() / 2 <= 131_072);
        let frames =
            unsafe { ode_decoder_read(self.0, output.as_mut_ptr(), (output.len() / 2) as c_int) };
        if frames < 0 {
            Err(self.error())
        } else {
            Ok(frames as usize)
        }
    }

    pub fn seek(&mut self, position_ms: u64) -> Result<u64, String> {
        let milliseconds = i64::try_from(position_ms).map_err(|_| "seek exceeds track limit")?;
        let result = unsafe { ode_decoder_seek(self.0, milliseconds) };
        if result < 0 {
            Err(self.error())
        } else {
            Ok(result as u64)
        }
    }

    fn error(&self) -> String {
        unsafe { CStr::from_ptr(ode_decoder_error(self.0)) }
            .to_string_lossy()
            .into_owned()
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { ode_decoder_close(self.0) }
    }
}
