//! Golden images: frames compared pixel for pixel with PNGs checked into
//! the repository, so rendering changes are seen in review.
//!
//! [`check`] compares a frame with `<dir>/<name>.png`. On a mismatch it
//! writes `<name>.actual.png` and `<name>.diff.png` next to it (the diff
//! shows changed pixels in magenta over a dimmed copy of the expected
//! image) and returns an error describing the difference. With
//! `NENO_UPDATE_GOLDEN=1` in the environment (`cargo xtask golden
//! --update`) it writes the frame as the new golden image instead.

use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

use crate::frame::Frame;

/// The environment variable that makes [`check`] update golden images.
pub const UPDATE_ENV: &str = "NENO_UPDATE_GOLDEN";

/// Why a frame doesn't match its golden image.
#[derive(Debug)]
pub enum GoldenError {
    /// There's no golden image yet. Run with `NENO_UPDATE_GOLDEN=1`.
    Missing(PathBuf),
    /// The golden image has a different size.
    Size {
        /// The golden image.
        path: PathBuf,
        /// Its size.
        expected: (u32, u32),
        /// The frame's size.
        actual: (u32, u32),
    },
    /// Pixels differ.
    Pixels {
        /// The golden image.
        path: PathBuf,
        /// How many pixels differ.
        count: usize,
        /// The first differing pixel, `(x, y)`.
        first: (u32, u32),
        /// Where the frame and the diff image were written.
        actual: PathBuf,
    },
    /// Reading or writing a PNG failed.
    Io(PathBuf, String),
}

impl std::fmt::Display for GoldenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GoldenError::Missing(path) => write!(
                f,
                "no golden image at {}; run `cargo xtask golden --update` to create it",
                path.display()
            ),
            GoldenError::Size {
                path,
                expected,
                actual,
            } => write!(
                f,
                "{} is {}x{} but the frame is {}x{}",
                path.display(),
                expected.0,
                expected.1,
                actual.0,
                actual.1
            ),
            GoldenError::Pixels {
                path,
                count,
                first,
                actual,
            } => write!(
                f,
                "{count} pixels differ from {} (first at {},{}); see {} and the .diff.png \
                 next to it, and run `cargo xtask golden --update` if the change is intended",
                path.display(),
                first.0,
                first.1,
                actual.display()
            ),
            GoldenError::Io(path, e) => write!(f, "{}: {e}", path.display()),
        }
    }
}

impl std::error::Error for GoldenError {}

/// Compares `frame` with `<dir>/<name>.png` (or updates it, see the
/// module docs).
pub fn check(dir: &Path, name: &str, frame: &Frame) -> Result<(), GoldenError> {
    let path = dir.join(format!("{name}.png"));
    let actual_path = dir.join(format!("{name}.actual.png"));
    let diff_path = dir.join(format!("{name}.diff.png"));
    if std::env::var_os(UPDATE_ENV).is_some_and(|v| v == "1") {
        write_png(&path, frame)?;
        let _ = std::fs::remove_file(&actual_path);
        let _ = std::fs::remove_file(&diff_path);
        return Ok(());
    }
    if !path.exists() {
        return Err(GoldenError::Missing(path));
    }
    let expected = read_png(&path)?;
    if (expected.width(), expected.height()) != (frame.width(), frame.height()) {
        write_png(&actual_path, frame)?;
        return Err(GoldenError::Size {
            path,
            expected: (expected.width(), expected.height()),
            actual: (frame.width(), frame.height()),
        });
    }
    let mut count = 0;
    let mut first = None;
    let mut diff = Vec::with_capacity(frame.pixels().len());
    for (i, (&e, &a)) in expected.pixels().iter().zip(frame.pixels()).enumerate() {
        if e == a {
            // Dimmed expected pixel.
            diff.push((e >> 2) & 0x003f_3f3f);
        } else {
            count += 1;
            let i = i as u32;
            first.get_or_insert((i % frame.width(), i / frame.width()));
            diff.push(0x00ff_00ff);
        }
    }
    if count == 0 {
        let _ = std::fs::remove_file(&actual_path);
        let _ = std::fs::remove_file(&diff_path);
        return Ok(());
    }
    write_png(&actual_path, frame)?;
    write_png(
        &diff_path,
        &Frame::from_pixels(frame.width(), frame.height(), diff),
    )?;
    Err(GoldenError::Pixels {
        path,
        count,
        first: first.unwrap_or_default(),
        actual: actual_path,
    })
}

/// Writes `frame` as an 8-bit RGB PNG.
pub fn write_png(path: &Path, frame: &Frame) -> Result<(), GoldenError> {
    let io = |e: &dyn std::fmt::Display| GoldenError::Io(path.to_owned(), e.to_string());
    let file = File::create(path).map_err(|e| io(&e))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), frame.width(), frame.height());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().map_err(|e| io(&e))?;
    let mut data = Vec::with_capacity(frame.pixels().len() * 3);
    for &p in frame.pixels() {
        data.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
    }
    writer.write_image_data(&data).map_err(|e| io(&e))?;
    writer.finish().map_err(|e| io(&e))
}

/// Reads an 8-bit RGB or RGBA PNG (alpha ignored) into a frame.
pub fn read_png(path: &Path) -> Result<Frame, GoldenError> {
    let io = |e: &dyn std::fmt::Display| GoldenError::Io(path.to_owned(), e.to_string());
    let file = File::open(path).map_err(|e| io(&e))?;
    let mut reader = png::Decoder::new(BufReader::new(file))
        .read_info()
        .map_err(|e| io(&e))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| io(&"image too large"))?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(|e| io(&e))?;
    let channels = match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgb, png::BitDepth::Eight) => 3,
        (png::ColorType::Rgba, png::BitDepth::Eight) => 4,
        other => return Err(io(&format!("unsupported PNG format {other:?}"))),
    };
    let pixels = buf[..info.buffer_size()]
        .chunks_exact(info.line_size)
        .flat_map(|line| {
            line.chunks_exact(channels)
                .take(info.width as usize)
                .map(|p| u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2]))
        })
        .collect();
    Ok(Frame::from_pixels(info.width, info.height, pixels))
}
