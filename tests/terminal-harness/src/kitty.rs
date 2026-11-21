//! Bounded observation of Kitty graphics in a PTY stream, not a terminal emulator.
//!
//! vt100 tracks ordinary cursor controls. Graphics are decoded here so tests can assert real
//! pixels, ownership and placement cleanup. Only direct PNG/RGB/RGBA transport is supported;
//! filesystem/shared-memory transport and animation/Unicode-placeholder protocols fail explicitly.
//! Protocol reference: https://sw.kovidgoyal.net/kitty/graphics-protocol/
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io::Cursor;
use std::num::NonZeroU16;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use flate2::{Decompress, FlushDecompress, Status};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub apc_bytes: usize,
    pub transfer_bytes: usize,
    pub image_pixels: u64,
    pub stored_bytes: usize,
    pub images: usize,
    pub placements: usize,
    pub events: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            apc_bytes: 64 * 1024,
            transfer_bytes: 64 * 1024 * 1024,
            image_pixels: 16 * 1024 * 1024,
            stored_bytes: 128 * 1024 * 1024,
            images: 256,
            placements: 512,
            events: 1024,
        }
    }
}

#[derive(Clone)]
pub struct Image {
    pub id: u32,
    pub generation: u64,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub png: Option<Arc<Vec<u8>>>,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("id", &self.id)
            .field("generation", &self.generation)
            .field("format", &self.format)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("rgba_bytes", &self.rgba.len())
            .field("png_bytes", &self.png.as_ref().map(|data| data.len()))
            .finish()
    }
}

impl Image {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let offset = (u64::from(y) * u64::from(self.width) + u64::from(x)) * 4;
        self.rgba.get(usize::try_from(offset).ok()?..)?.get(..4)?.try_into().ok()
    }
    fn bytes(&self) -> usize {
        self.rgba.len() + self.png.as_ref().map_or(0, |png| png.len())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Geometry {
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub columns: u32,
    pub rows: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub z: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub image_id: u32,
    pub placement_id: u32,
    pub generation: u64,
    /// Zero-based terminal cell coordinates at the completed placement command.
    pub row: u16,
    pub column: u16,
    pub geometry: Geometry,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    Upload {
        image_id: u32,
        generation: u64,
        width: u32,
        height: u32,
        format: u32,
    },
    Place(Placement),
    Delete {
        mode: char,
        image_id: Option<u32>,
        placement_id: Option<u32>,
        placements: usize,
        images: usize,
    },
    Query {
        image_id: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub sequence: u64,
    pub kind: EventKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub uploads: u64,
    pub placements: u64,
    pub deletions: u64,
    pub queries: u64,
    pub decoded_bytes: u64,
}

#[derive(Default)]
enum Scan {
    #[default]
    Ground,
    Escape,
    ApcStart,
    Apc {
        bytes: Vec<u8>,
        escaped: bool,
    },
    Ignore {
        escaped: bool,
        osc: bool,
    },
    Discard {
        escaped: bool,
    },
}

type Header = BTreeMap<u8, String>;
struct Transfer {
    header: Header,
    data: Vec<u8>,
}

pub struct Kitty {
    cursor: vt100::Parser,
    viewport: (u16, u16),
    cell_pixels: (u32, u32),
    scan: Scan,
    transfer: Option<Transfer>,
    images: BTreeMap<u32, Image>,
    placements: BTreeMap<(u32, u32), Placement>,
    events: VecDeque<Event>,
    replies: Vec<Vec<u8>>,
    stats: Stats,
    sequence: u64,
    generation: u64,
    anonymous_placement: u32,
    stored_bytes: usize,
    limits: Limits,
}

impl Default for Kitty {
    fn default() -> Self {
        Self::new(44, 120)
    }
}

impl Kitty {
    pub fn new(rows: u16, columns: u16) -> Self {
        Self::with_limits(rows, columns, Limits::default())
    }
    pub fn with_limits(rows: u16, columns: u16, limits: Limits) -> Self {
        let rows = rows.clamp(1, 512);
        let columns = columns.clamp(1, 1024);
        Self {
            cursor: vt100::Parser::new(
                NonZeroU16::new(rows).unwrap(),
                NonZeroU16::new(columns).unwrap(),
                0,
            ),
            viewport: (rows, columns),
            cell_pixels: (8, 16),
            scan: Scan::Ground,
            transfer: None,
            images: BTreeMap::new(),
            placements: BTreeMap::new(),
            events: VecDeque::new(),
            replies: Vec::new(),
            stats: Stats::default(),
            sequence: 0,
            generation: 0,
            anonymous_placement: 0,
            stored_bytes: 0,
            limits,
        }
    }
    pub fn resize(&mut self, rows: u16, columns: u16) {
        self.viewport = (rows.clamp(1, 512), columns.clamp(1, 1024));
        self.cursor.set_size(
            NonZeroU16::new(self.viewport.0).unwrap(),
            NonZeroU16::new(self.viewport.1).unwrap(),
        );
    }
    pub fn set_cell_size(&mut self, width: u32, height: u32) {
        self.cell_pixels = (width.clamp(1, 1024), height.clamp(1, 1024));
    }
    pub fn images(&self) -> &BTreeMap<u32, Image> {
        &self.images
    }
    pub fn placements(&self) -> &BTreeMap<(u32, u32), Placement> {
        &self.placements
    }
    pub fn events(&self) -> &VecDeque<Event> {
        &self.events
    }
    pub fn stats(&self) -> Stats {
        self.stats
    }
    pub fn event_sequence(&self) -> u64 {
        self.sequence
    }
    pub fn take_replies(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.replies)
    }

    /// Feed only new output bytes. Fragmentation has no effect on observations.
    /// Errors drop the rejected transfer; oversized APCs are discarded through their terminator.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<()> {
        let mut first_error = None;
        for &byte in bytes {
            let state = std::mem::take(&mut self.scan);
            match state {
                Scan::Ground => {
                    if byte == 0x1b {
                        self.scan = Scan::Escape;
                    } else {
                        self.cursor.process(&[byte]);
                    }
                },
                Scan::Escape => {
                    match byte {
                        b'_' => self.scan = Scan::ApcStart,
                        0x1b => {
                            self.cursor.process(&[0x1b]);
                            self.scan = Scan::Escape;
                        },
                        b']' | b'P' | b'^' | b'X' => {
                            self.cursor.process(&[0x1b, byte]);
                            self.scan = Scan::Ignore { escaped: false, osc: byte == b']' };
                        },
                        _ => self.cursor.process(&[0x1b, byte]),
                    }
                },
                Scan::ApcStart => {
                    self.scan = if byte == b'G' {
                        // APCs do not move vt100's cursor. Cancel any preceding incomplete ESC.
                        self.cursor.process(&[0x18]);
                        Scan::Apc { bytes: Vec::new(), escaped: false }
                    } else {
                        Scan::Discard { escaped: byte == 0x1b }
                    }
                },
                Scan::Apc { mut bytes, escaped } => {
                    if escaped && byte == b'\\' {
                        if let Err(error) = self.command(&bytes) {
                            self.transfer = None;
                            first_error.get_or_insert(error);
                        }
                    } else if byte == 0x1b {
                        self.scan = Scan::Apc { bytes, escaped: true };
                    } else if escaped {
                        self.transfer = None;
                        self.scan = Scan::Discard { escaped: false };
                        first_error.get_or_insert_with(|| {
                            anyhow::anyhow!("unexpected escape inside Kitty APC")
                        });
                    } else if bytes.len() >= self.limits.apc_bytes {
                        self.transfer = None;
                        self.scan = Scan::Discard { escaped: false };
                        first_error.get_or_insert_with(|| {
                            anyhow::anyhow!("Kitty APC exceeds inspector limit")
                        });
                    } else {
                        bytes.push(byte);
                        self.scan = Scan::Apc { bytes, escaped: false };
                    }
                },
                Scan::Discard { escaped } => {
                    if !(escaped && byte == b'\\') {
                        self.scan = Scan::Discard { escaped: byte == 0x1b };
                    }
                },
                Scan::Ignore { escaped, osc } => {
                    self.cursor.process(&[byte]);
                    if !(escaped && byte == b'\\' || osc && byte == 7) {
                        self.scan = Scan::Ignore { escaped: byte == 0x1b, osc };
                    }
                },
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn record(&mut self, kind: EventKind) {
        self.sequence += 1;
        if self.limits.events == 0 {
            return;
        }
        if self.events.len() == self.limits.events {
            self.events.pop_front();
        }
        self.events.push_back(Event { sequence: self.sequence, kind });
    }

    fn command(&mut self, command: &[u8]) -> Result<()> {
        let split = command.iter().position(|byte| *byte == b';').unwrap_or(command.len());
        let header = parse_header(&command[..split])?;
        let payload = command.get(split + 1..).unwrap_or_default();
        let action = header.get(&b'a').map(String::as_str);
        if action == Some("d") {
            return self.delete(&header);
        }
        if action == Some("p") {
            ensure!(self.transfer.is_none(), "placement interrupted a chunked Kitty transfer");
            ensure!(payload.is_empty(), "Kitty placement has unexpected payload");
            return self.place(&header);
        }
        if action.is_none() &&
            self.transfer.is_none() &&
            !header.contains_key(&b'f') &&
            (payload == b"OK" ||
                payload.starts_with(b"EINVAL:") ||
                payload.starts_with(b"ENOENT:"))
        {
            return Ok(()); // A terminal response echoed by a PTY is not an image upload.
        }
        ensure!(
            matches!(action, None | Some("t" | "T" | "q")),
            "unsupported Kitty graphics action"
        );
        if self.transfer.is_some() {
            ensure!(
                action.is_none() && header.keys().all(|key| matches!(*key, b'm' | b'q')),
                "unexpected command inside a chunked Kitty transfer"
            );
        } else {
            ensure!(
                header.get(&b't').is_none_or(|value| value == "d"),
                "external Kitty transport is unsupported"
            );
            ensure!(!header.contains_key(&b'I'), "Kitty image numbers are unsupported");
            ensure!(
                number(&header, b'i')?.is_some_and(|id| id > 0),
                "Kitty transfer requires a positive image ID"
            );
            self.transfer = Some(Transfer { header: header.clone(), data: Vec::new() });
        }
        let more = number(&header, b'm')?.unwrap_or(0);
        ensure!(more <= 1, "invalid Kitty continuation flag");
        let decoded = STANDARD.decode(payload).context("invalid Kitty base64 payload")?;
        let transfer = self.transfer.as_mut().expect("created transfer");
        ensure!(
            transfer
                .data
                .len()
                .checked_add(decoded.len())
                .is_some_and(|size| size <= self.limits.transfer_bytes),
            "Kitty transfer exceeds inspector limit"
        );
        transfer.data.extend_from_slice(&decoded);
        if more == 1 {
            return Ok(());
        }
        let transfer = self.transfer.take().expect("completed transfer");
        let id = number(&transfer.header, b'i')?.context("missing Kitty image ID")?;
        let image = decode_image(id, &transfer.header, transfer.data, self.limits)?;
        if transfer.header.get(&b'a').is_some_and(|action| action == "q") {
            self.stats.queries += 1;
            self.record(EventKind::Query { image_id: id });
            if number(&transfer.header, b'q')?.unwrap_or(0) == 0 {
                ensure!(self.replies.len() < 64, "too many unread Kitty query replies");
                self.replies.push(format!("\x1b_Gi={id};OK\x1b\\").into_bytes());
            }
            return Ok(());
        }
        let old_bytes = self.images.get(&id).map_or(0, Image::bytes);
        let total = self.stored_bytes - old_bytes + image.bytes();
        ensure!(
            total <= self.limits.stored_bytes,
            "stored Kitty images exceed inspector byte limit"
        );
        ensure!(
            self.images.contains_key(&id) || self.images.len() < self.limits.images,
            "too many stored Kitty images"
        );
        self.placements.retain(|(image, _), _| *image != id);
        self.generation += 1;
        let image = Image { generation: self.generation, ..image };
        self.stats.uploads += 1;
        self.stats.decoded_bytes = self.stats.decoded_bytes.saturating_add(image.rgba.len() as u64);
        self.record(EventKind::Upload {
            image_id: id,
            generation: image.generation,
            width: image.width,
            height: image.height,
            format: image.format,
        });
        self.stored_bytes = total;
        self.images.insert(id, image);
        if transfer.header.get(&b'a').is_some_and(|action| action == "T") {
            self.place(&transfer.header)?;
        }
        Ok(())
    }

    fn place(&mut self, header: &Header) -> Result<()> {
        ensure!(
            !header.contains_key(&b'U') && !header.contains_key(&b'P'),
            "relative/Unicode Kitty placements are unsupported"
        );
        let id = number(header, b'i')?.context("Kitty placement has no image ID")?;
        let image = self
            .images
            .get(&id)
            .context("Kitty placement references an unknown image")?;
        let x = number(header, b'x')?.unwrap_or(0);
        let y = number(header, b'y')?.unwrap_or(0);
        let width = number(header, b'w')?
            .filter(|value| *value > 0)
            .unwrap_or(image.width)
            .min(image.width.saturating_sub(x));
        let height = number(header, b'h')?
            .filter(|value| *value > 0)
            .unwrap_or(image.height)
            .min(image.height.saturating_sub(y));
        ensure!(width > 0 && height > 0, "Kitty source rectangle does not intersect image");
        let columns = number(header, b'c')?.filter(|value| *value > 0);
        let rows = number(header, b'r')?.filter(|value| *value > 0);
        let (columns, rows) = match (columns, rows) {
            (Some(c), Some(r)) => (c, r),
            (Some(c), None) => {
                (c, scaled_cells(c, self.cell_pixels.0, height, width, self.cell_pixels.1)?)
            },
            (None, Some(r)) => {
                (scaled_cells(r, self.cell_pixels.1, width, height, self.cell_pixels.0)?, r)
            },
            (None, None) => {
                (width.div_ceil(self.cell_pixels.0), height.div_ceil(self.cell_pixels.1))
            },
        };
        ensure!(
            columns <= 65535 && rows <= 65535,
            "Kitty placement geometry exceeds inspector limit"
        );
        let placement_id = number(header, b'p')?.unwrap_or(0);
        let key_id = if placement_id == 0 {
            self.anonymous_placement = self
                .anonymous_placement
                .checked_add(1)
                .context("anonymous Kitty placement ID overflow")?;
            while self.placements.contains_key(&(id, self.anonymous_placement)) {
                self.anonymous_placement = self
                    .anonymous_placement
                    .checked_add(1)
                    .context("anonymous Kitty placement ID overflow")?;
            }
            self.anonymous_placement
        } else {
            placement_id
        };
        ensure!(
            self.placements.contains_key(&(id, key_id)) ||
                self.placements.len() < self.limits.placements,
            "too many Kitty placements"
        );
        let (row, column) = self.cursor.screen().cursor_position();
        let placement = Placement {
            image_id: id,
            placement_id,
            generation: image.generation,
            row,
            column,
            geometry: Geometry {
                source_x: x,
                source_y: y,
                source_width: width,
                source_height: height,
                columns,
                rows,
                offset_x: number(header, b'X')?.unwrap_or(0),
                offset_y: number(header, b'Y')?.unwrap_or(0),
                z: signed_number(header, b'z')?.unwrap_or(0),
            },
        };
        self.placements.insert((id, key_id), placement.clone());
        self.stats.placements += 1;
        self.record(EventKind::Place(placement));
        if number(header, b'C')?.unwrap_or(0) == 0 {
            let target_row = (u32::from(row) + rows).min(u32::from(self.viewport.0 - 1));
            let target_column = (u32::from(column) + columns).min(u32::from(self.viewport.1 - 1));
            self.cursor
                .process(format!("\x1b[{};{}H", target_row + 1, target_column + 1).as_bytes());
        }
        Ok(())
    }

    fn delete(&mut self, header: &Header) -> Result<()> {
        self.transfer = None; // Any delete command aborts a partial upload, per the protocol.
        let mode = header.get(&b'd').map(String::as_str).unwrap_or("a");
        ensure!(mode.len() == 1, "invalid Kitty deletion mode");
        let mode = mode.as_bytes()[0] as char;
        let id = number(header, b'i')?;
        let pid = number(header, b'p')?;
        let x = number(header, b'x')?;
        let y = number(header, b'y')?;
        let z = signed_number(header, b'z')?;
        let (cursor_row, cursor_column) = self.cursor.screen().cursor_position();
        let lower = mode.to_ascii_lowercase();
        ensure!(
            matches!(lower, 'a' | 'i' | 'p' | 'c' | 'x' | 'y' | 'z' | 'q' | 'r'),
            "unsupported Kitty deletion mode"
        );
        if lower == 'i' {
            ensure!(id.is_some(), "image deletion requires an image ID");
        }
        if matches!(lower, 'p' | 'q' | 'r') {
            ensure!(x.is_some() && y.is_some(), "Kitty deletion requires x/y");
        }
        if lower == 'q' || lower == 'z' {
            ensure!(z.is_some(), "Kitty deletion requires z");
        }
        if lower == 'x' {
            ensure!(x.is_some(), "Kitty column deletion requires x");
        }
        if lower == 'y' {
            ensure!(y.is_some(), "Kitty row deletion requires y");
        }
        let mut affected = Vec::new();
        let before = self.placements.len();
        self.placements.retain(|_, placement| {
            let at = |column: u32, row: u32| {
                column > u32::from(placement.column) &&
                    row > u32::from(placement.row) &&
                    column < u32::from(placement.column) + 1 + placement.geometry.columns &&
                    row < u32::from(placement.row) + 1 + placement.geometry.rows
            };
            let selected = match lower {
                'a' => placement.row < self.viewport.0 && placement.column < self.viewport.1,
                'i' => {
                    Some(placement.image_id) == id &&
                        pid.is_none_or(|pid| placement.placement_id == pid)
                },
                'p' => at(x.unwrap(), y.unwrap()),
                'c' => at(u32::from(cursor_column) + 1, u32::from(cursor_row) + 1),
                'q' => at(x.unwrap(), y.unwrap()) && Some(placement.geometry.z) == z,
                'x' => at(x.unwrap(), u32::from(placement.row) + 1),
                'y' => at(u32::from(placement.column) + 1, y.unwrap()),
                'z' => Some(placement.geometry.z) == z,
                'r' => placement.image_id >= x.unwrap() && placement.image_id <= y.unwrap(),
                _ => false,
            };
            if selected {
                affected.push(placement.image_id);
            }
            !selected
        });
        if lower == 'i' {
            affected.push(id.unwrap());
        }
        let mut removed = 0;
        if mode.is_ascii_uppercase() {
            if lower == 'r' {
                affected.extend(
                    self.images
                        .keys()
                        .copied()
                        .filter(|id| *id >= x.unwrap() && *id <= y.unwrap()),
                );
            }
            affected.sort_unstable();
            affected.dedup();
            for id in affected {
                if !self.placements.values().any(|placement| placement.image_id == id) &&
                    let Some(image) = self.images.remove(&id)
                {
                    self.stored_bytes -= image.bytes();
                    removed += 1;
                }
            }
        }
        self.stats.deletions += 1;
        self.record(EventKind::Delete {
            mode,
            image_id: id,
            placement_id: pid,
            placements: before - self.placements.len(),
            images: removed,
        });
        Ok(())
    }
}

fn parse_header(bytes: &[u8]) -> Result<Header> {
    ensure!(bytes.len() <= 1024 && bytes.is_ascii(), "invalid/oversized Kitty control header");
    let text = std::str::from_utf8(bytes)?;
    let mut header = Header::new();
    for field in text.split(',') {
        if field.is_empty() {
            continue;
        }
        let (key, value) = field.split_once('=').context("invalid Kitty control field")?;
        ensure!(
            key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() && !value.is_empty(),
            "invalid Kitty control field"
        );
        ensure!(
            header.insert(key.as_bytes()[0], value.to_owned()).is_none(),
            "duplicate Kitty control field"
        );
    }
    Ok(header)
}
fn number(header: &Header, key: u8) -> Result<Option<u32>> {
    header
        .get(&key)
        .map(|value| value.parse().context("invalid unsigned Kitty control value"))
        .transpose()
}
fn signed_number(header: &Header, key: u8) -> Result<Option<i32>> {
    header
        .get(&key)
        .map(|value| value.parse().context("invalid signed Kitty control value"))
        .transpose()
}
fn scaled_cells(
    count: u32,
    cell: u32,
    numerator: u32,
    denominator: u32,
    other_cell: u32,
) -> Result<u32> {
    let value = u64::from(count)
        .checked_mul(u64::from(cell))
        .and_then(|value| value.checked_mul(u64::from(numerator)))
        .context("Kitty geometry overflow")?;
    u32::try_from(value.div_ceil(u64::from(denominator) * u64::from(other_cell)))
        .context("Kitty geometry overflow")
}
fn pixel_length(width: u32, height: u32, channels: usize, limits: Limits) -> Result<usize> {
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        width > 0 && height > 0 && width <= 8192 && height <= 8192 && pixels <= limits.image_pixels,
        "Kitty image dimensions exceed inspector limit"
    );
    usize::try_from(pixels)
        .ok()
        .and_then(|pixels| pixels.checked_mul(channels))
        .context("Kitty pixel length overflow")
}
fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut decoder = Decompress::new(true);
    let mut output = Vec::new();
    loop {
        let input_at = usize::try_from(decoder.total_in())?;
        let output_at = decoder.total_out();
        let mut chunk = [0u8; 8192];
        let status = decoder
            .decompress(&data[input_at..], &mut chunk, FlushDecompress::Finish)
            .context("invalid Kitty zlib payload")?;
        let written = usize::try_from(decoder.total_out() - output_at)?;
        ensure!(
            output.len().checked_add(written).is_some_and(|length| length <= limit),
            "inflated Kitty data exceeds inspector limit"
        );
        output.extend_from_slice(&chunk[..written]);
        if status == Status::StreamEnd {
            ensure!(
                decoder.total_in() as usize == data.len(),
                "trailing data after Kitty zlib stream"
            );
            return Ok(output);
        }
        ensure!(
            decoder.total_in() as usize > input_at || written > 0,
            "truncated Kitty zlib stream"
        );
    }
}
fn decode_image(id: u32, header: &Header, data: Vec<u8>, limits: Limits) -> Result<Image> {
    let format = number(header, b'f')?.unwrap_or(32);
    ensure!(matches!(format, 24 | 32 | 100), "unsupported Kitty pixel format");
    let data = match header.get(&b'o').map(String::as_str) {
        None => data,
        Some("z") => inflate(&data, limits.transfer_bytes)?,
        _ => bail!("unsupported Kitty compression"),
    };
    let (width, height, rgba, png) = if format == 100 {
        let (width, height) =
            image::ImageReader::with_format(Cursor::new(&data), image::ImageFormat::Png)
                .into_dimensions()
                .context("invalid Kitty PNG header")?;
        pixel_length(width, height, 4, limits)?;
        let mut reader =
            image::ImageReader::with_format(Cursor::new(&data), image::ImageFormat::Png);
        let mut allocation = image::Limits::default();
        allocation.max_image_width = Some(8192);
        allocation.max_image_height = Some(8192);
        allocation.max_alloc = Some(limits.image_pixels.saturating_mul(4).min(64 * 1024 * 1024));
        reader.limits(allocation);
        let pixels = reader.decode().context("invalid/bounded Kitty PNG")?.into_rgba8();
        (width, height, pixels.into_raw(), Some(Arc::new(data)))
    } else {
        let width = number(header, b's')?.context("Kitty raw image has no width")?;
        let height = number(header, b'v')?.context("Kitty raw image has no height")?;
        let channels = if format == 24 { 3 } else { 4 };
        ensure!(
            data.len() == pixel_length(width, height, channels, limits)?,
            "Kitty raw pixel length does not match dimensions"
        );
        let rgba = if format == 24 {
            let mut rgba = Vec::with_capacity(pixel_length(width, height, 4, limits)?);
            for pixel in data.chunks_exact(3) {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            rgba
        } else {
            data
        };
        (width, height, rgba, None)
    };
    Ok(Image {
        id,
        generation: 0,
        format,
        width,
        height,
        rgba: Arc::new(rgba),
        png,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn frame(header: &str, bytes: &[u8]) -> Vec<u8> {
        format!("\x1b_G{header};{}\x1b\\", STANDARD.encode(bytes)).into_bytes()
    }
    fn control(header: &str) -> Vec<u8> {
        format!("\x1b_G{header}\x1b\\").into_bytes()
    }
    fn raw(id: u32, pixels: &[u8]) -> Vec<u8> {
        frame(&format!("a=t,f=32,s=2,v=1,i={id},q=2"), pixels)
    }
    fn png() -> Vec<u8> {
        let image = image::RgbaImage::from_raw(2, 2, vec![
            255, 0, 0, 0, 0, 255, 0, 255, 0, 0, 255, 128, 255, 255, 255, 255,
        ])
        .unwrap();
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }
    fn zlib(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn every_escape_header_payload_boundary_preserves_real_rgb_and_placement_geometry() {
        let mut stream = b"ordinary text\x1b[6;5H".to_vec();
        stream.extend(frame("a=t,f=24,s=2,v=1,i=9,m=1,q=2", &[255, 0, 0]));
        stream.extend(frame("m=1,q=2", &[0, 255, 0]));
        stream.extend(frame("m=0,q=2", &[]));
        stream.extend(control("a=p,i=9,p=7,c=4,r=2,x=0,y=0,w=2,h=1,C=1,z=-20,q=2"));
        for split in 0..=stream.len() {
            let mut kitty = Kitty::new(20, 40);
            kitty.feed(&stream[..split]).unwrap();
            kitty.feed(&stream[split..]).unwrap();
            let image = &kitty.images()[&9];
            assert_eq!(image.format, 24);
            assert_eq!(image.pixel(0, 0), Some([255, 0, 0, 255]));
            assert_eq!(image.pixel(1, 0), Some([0, 255, 0, 255]));
            let placement = &kitty.placements()[&(9, 7)];
            assert_eq!((placement.row, placement.column), (5, 4));
            assert_eq!(
                (placement.geometry.columns, placement.geometry.rows, placement.geometry.z),
                (4, 2, -20)
            );
            assert_eq!((placement.geometry.source_width, placement.geometry.source_height), (2, 1));
            assert_eq!(kitty.stats().uploads, 1);
            assert!(kitty.take_replies().is_empty());
        }
    }

    #[test]
    fn png_and_zlib_raw_decode_real_alpha_and_color_one_byte_at_a_time() {
        let bytes = png();
        let mut kitty = Kitty::default();
        for byte in frame("a=T,f=100,i=10,p=1,c=2,r=2,C=1,q=2", &bytes) {
            kitty.feed(&[byte]).unwrap();
        }
        let image = &kitty.images()[&10];
        assert_eq!(image.dimensions(), (2, 2));
        assert_eq!(image.png.as_deref().map(Vec::as_slice), Some(bytes.as_slice()));
        assert_eq!(image.pixel(0, 0), Some([255, 0, 0, 0]));
        assert_eq!(image.pixel(0, 1), Some([0, 0, 255, 128]));
        assert!(kitty.placements().contains_key(&(10, 1)));
        let rgba = [17, 29, 41, 3, 54, 65, 76, 255];
        let compressed = zlib(&rgba);
        let split = compressed.len() / 2;
        kitty
            .feed(&frame("a=t,f=32,s=2,v=1,i=11,o=z,m=1,q=2", &compressed[..split]))
            .unwrap();
        assert!(!kitty.images().contains_key(&11));
        kitty.feed(&frame("m=0,q=2", &compressed[split..])).unwrap();
        assert_eq!(kitty.images()[&11].rgba.as_slice(), rgba);
        assert_eq!(kitty.images()[&11].pixel(0, 0), Some([17, 29, 41, 3]));
    }

    #[test]
    fn reused_image_ids_invalidate_every_old_placement_and_keep_new_pixels() {
        let mut kitty = Kitty::default();
        kitty.feed(&raw(2, &[1, 2, 3, 255, 4, 5, 6, 255])).unwrap();
        kitty.feed(&control("a=p,i=2,p=8,c=2,r=1,C=1,q=2")).unwrap();
        let old_generation = kitty.images()[&2].generation;
        kitty.feed(&raw(2, &[99, 88, 77, 255, 66, 55, 44, 255])).unwrap();
        assert!(kitty.placements().is_empty());
        assert!(kitty.images()[&2].generation > old_generation);
        assert_eq!(kitty.images()[&2].pixel(0, 0), Some([99, 88, 77, 255]));
        kitty.feed(&control("a=p,i=2,p=8,c=3,r=2,C=1,q=2")).unwrap();
        assert_eq!(kitty.placements()[&(2, 8)].generation, kitty.images()[&2].generation);
        assert_eq!(kitty.stats().uploads, 2);
    }

    #[test]
    fn lowercase_deletes_keep_data_uppercase_frees_only_unreferenced_target_data() {
        let mut kitty = Kitty::default();
        for id in [1, 2, 3] {
            kitty.feed(&raw(id, &[0; 8])).unwrap();
        }
        kitty.feed(&control("a=p,i=1,p=1,c=2,r=2,C=1,q=2")).unwrap();
        kitty.feed(&control("a=p,i=1,p=2,c=2,r=2,C=1,q=2")).unwrap();
        kitty.feed(&control("a=d,d=I,i=1,p=1,q=2")).unwrap();
        assert!(kitty.images().contains_key(&1));
        assert!(!kitty.placements().contains_key(&(1, 1)));
        assert!(kitty.placements().contains_key(&(1, 2)));
        kitty.feed(&control("a=d,d=i,i=1,q=2")).unwrap();
        assert!(kitty.placements().is_empty());
        assert!(kitty.images().contains_key(&1));
        kitty.feed(&control("a=p,i=1,p=1,c=2,r=2,C=1,q=2")).unwrap();
        kitty.feed(&control("a=p,i=2,p=2,c=2,r=2,C=1,q=2")).unwrap();
        kitty.feed(&control("a=d,d=A,q=2")).unwrap();
        assert!(kitty.placements().is_empty());
        assert!(!kitty.images().contains_key(&1) && !kitty.images().contains_key(&2));
        assert!(
            kitty.images().contains_key(&3),
            "unplaced cached image was not visible and must survive d=A"
        );
        kitty.feed(&control("a=d,d=I,i=3,q=2")).unwrap();
        assert!(kitty.images().is_empty());
    }

    #[test]
    fn cell_deletion_is_not_placement_id_deletion_and_preserves_other_references() {
        let mut kitty = Kitty::new(20, 40);
        kitty.feed(&raw(5, &[0; 8])).unwrap();
        kitty.feed(b"\x1b[3;4H").unwrap();
        kitty.feed(&control("a=p,i=5,p=42,c=3,r=2,C=1,q=2")).unwrap();
        kitty.feed(b"\x1b[10;10H").unwrap();
        kitty.feed(&control("a=p,i=5,p=43,c=2,r=1,C=1,q=2")).unwrap();
        kitty.feed(&control("a=d,d=P,x=5,y=4,q=2")).unwrap();
        assert!(!kitty.placements().contains_key(&(5, 42)));
        assert!(kitty.placements().contains_key(&(5, 43)));
        assert!(kitty.images().contains_key(&5));
        kitty.feed(&control("a=d,d=p,x=10,y=10,q=2")).unwrap();
        assert!(kitty.placements().is_empty());
        assert!(kitty.images().contains_key(&5));
    }

    #[test]
    fn query_responses_require_valid_image_data_and_do_not_create_graphics() {
        let mut kitty = Kitty::default();
        kitty.feed(&frame("a=q,i=31337,f=24,s=1,v=1,t=d", &[0, 0, 0])).unwrap();
        assert_eq!(kitty.take_replies(), [b"\x1b_Gi=31337;OK\x1b\\".to_vec()]);
        assert!(kitty.images().is_empty() && kitty.placements().is_empty());
        assert_eq!(kitty.stats().queries, 1);
        assert_eq!(kitty.stats().uploads, 0);
        kitty.feed(&frame("a=q,i=1,f=24,s=1,v=1,q=2", &[0, 0, 0])).unwrap();
        assert!(kitty.take_replies().is_empty());
        assert!(kitty.feed(&frame("a=q,i=0,f=24,s=1,v=1", &[0, 0, 0])).is_err());
        assert!(kitty.feed(&frame("a=q,i=7,f=24,s=1,v=1", &[0])).is_err());
        assert!(kitty.take_replies().is_empty());
    }

    #[test]
    fn malformed_external_or_bomb_payloads_are_rejected_and_parser_resynchronizes() {
        let mut kitty = Kitty::default();
        for command in [
            b"\x1b_Ga=t,i=1,f=24,s=2,v=1;!!!!\x1b\\".to_vec(),
            frame("a=t,i=1,f=24,s=2,v=1", &[1]),
            frame("a=t,i=1,f=32,s=999999999,v=1", &[0; 4]),
            frame("a=t,i=1,f=100", b"not png"),
            frame("a=t,i=1,t=f,f=100", b"/etc/passwd"),
            frame("a=t,i=1,f=32,s=2,v=1,o=z", b"not zlib"),
        ] {
            assert!(kitty.feed(&command).is_err());
        }
        let mut compressed = zlib(&[0; 8]);
        compressed.truncate(compressed.len() - 2);
        assert!(kitty.feed(&frame("a=t,i=1,f=32,s=2,v=1,o=z", &compressed)).is_err());
        kitty.feed(&raw(3, &[7; 8])).unwrap();
        assert_eq!(kitty.images()[&3].pixel(0, 0), Some([7; 4]));
        let mut bounded =
            Kitty::with_limits(20, 40, Limits { transfer_bytes: 64, ..Default::default() });
        assert!(
            bounded
                .feed(&frame("a=t,i=1,f=32,s=2,v=1,o=z", &zlib(&[0; 8192])))
                .is_err()
        );
        assert!(bounded.images().is_empty());
    }

    #[test]
    fn apc_memory_image_budget_and_event_history_are_bounded_without_evicting_live_images() {
        let mut kitty = Kitty::with_limits(20, 40, Limits {
            apc_bytes: 64,
            stored_bytes: 8,
            events: 3,
            ..Default::default()
        });
        let mut oversized = b"\x1b_G".to_vec();
        oversized.extend([b'x'; 65]);
        assert!(kitty.feed(&oversized).is_err());
        kitty.feed(b"rest of rejected APC\x1b\\").unwrap();
        kitty.feed(&raw(1, &[0; 8])).unwrap();
        assert!(kitty.feed(&raw(2, &[0; 8])).is_err());
        assert_eq!(kitty.images().keys().copied().collect::<Vec<_>>(), [1]);
        for _ in 0..10 {
            kitty.feed(&control("a=p,i=1,p=1,c=1,r=1,C=1,q=2")).unwrap();
        }
        assert_eq!(kitty.placements().len(), 1);
        assert_eq!(kitty.events().len(), 3);
        assert!(kitty.events().front().unwrap().sequence > 1);
        assert_eq!(kitty.stats().placements, 10);
    }

    #[test]
    fn any_delete_aborts_partial_upload_unknown_apcs_and_control_strings_are_not_images() {
        let mut kitty = Kitty::new(20, 40);
        kitty.feed(&frame("a=t,i=1,f=24,s=2,v=1,m=1,q=2", &[1, 2, 3])).unwrap();
        kitty.feed(&control("a=d,d=a,q=2")).unwrap();
        assert!(kitty.images().is_empty());
        kitty
            .feed(b"\x1b_other APC\x1b\\\x1b]0;window title\x07\x1b[8;12H")
            .unwrap();
        kitty.feed(&raw(2, &[0; 8])).unwrap();
        kitty.feed(&control("a=p,i=2,p=1,c=2,r=1,C=1,q=2")).unwrap();
        assert_eq!((kitty.placements()[&(2, 1)].row, kitty.placements()[&(2, 1)].column), (7, 11));
        assert_eq!(kitty.stats().uploads, 1);
        kitty.resize(10, 20);
        kitty.feed(b"\x1b[99;99H").unwrap();
        kitty.feed(&control("a=p,i=2,p=2,c=2,r=1,C=1,q=2")).unwrap();
        assert_eq!((kitty.placements()[&(2, 2)].row, kitty.placements()[&(2, 2)].column), (9, 19));
    }
}
