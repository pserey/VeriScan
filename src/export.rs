//! Writing captures to disk. Phase 2 covers TIFF; later formats join here.

use std::fmt;
use std::fs::{self, File};
use std::io::{BufWriter, Seek, Write};
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use tiff::encoder::{Rational, TiffEncoder, TiffKind, colortype};
use tiff::tags::ResolutionUnit;

use crate::scanner::{Samples, ScanImage};

/// Classic TIFF offsets are 32-bit; switch to BigTIFF well before 4 GiB.
const BIG_TIFF_BYTES: u64 = 3 << 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportError(pub String);

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ExportError {}

impl From<std::io::Error> for ExportError {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<tiff::TiffError> for ExportError {
    fn from(error: tiff::TiffError) -> Self {
        Self(error.to_string())
    }
}

/// The first unused automatic name in `dir`, such as
/// `VeriScan-2026-12-01-001.tif`.
pub fn automatic_name(dir: &Path, date: NaiveDate, extension: &str) -> PathBuf {
    (1..)
        .map(|n| dir.join(format!("VeriScan-{date}-{n:03}.{extension}")))
        .find(|path| !path.exists())
        .expect("an unused name")
}

/// Saves `image` as a TIFF in `dir` under the next automatic name and
/// returns the path.
pub fn save_tiff(image: &ScanImage, dir: &Path, date: NaiveDate) -> Result<PathBuf, ExportError> {
    fs::create_dir_all(dir)?;
    loop {
        let path = automatic_name(dir, date, "tif");
        match publish(&path, |file| write_tiff(image, file)) {
            Err(Publish::Exists) => continue,
            Err(Publish::Failed(error)) => return Err(error),
            Ok(()) => return Ok(path),
        }
    }
}

enum Publish {
    Exists,
    Failed(ExportError),
}

/// Writes to a hidden staging file, then links it to `path` only if `path`
/// does not exist, so a file never appears half-written or overwrites one.
fn publish(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), ExportError>,
) -> Result<(), Publish> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export");
    let staging = path.with_file_name(format!(".{name}.partial"));
    let result = (|| {
        let mut file = BufWriter::new(File::create(&staging)?);
        write(&mut file)?;
        file.flush()?;
        file.get_ref().sync_all()?;
        Ok::<_, ExportError>(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&staging);
        return Err(Publish::Failed(error));
    }
    let linked = fs::hard_link(&staging, path);
    let _ = fs::remove_file(&staging);
    match linked {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(Publish::Exists),
        Err(error) => Err(Publish::Failed(error.into())),
    }
}

/// Encodes `image` at its acquired depth, with its dpi.
pub fn write_tiff<W: Write + Seek>(image: &ScanImage, writer: W) -> Result<(), ExportError> {
    let bytes = u64::from(image.width)
        * u64::from(image.height)
        * u64::from(image.channels)
        * u64::from(image.bits_per_channel() / 8);
    if bytes >= BIG_TIFF_BYTES {
        encode(image, &mut TiffEncoder::new_big(writer)?)
    } else {
        encode(image, &mut TiffEncoder::new(writer)?)
    }
}

fn encode<W: Write + Seek, K: TiffKind>(
    image: &ScanImage,
    encoder: &mut TiffEncoder<W, K>,
) -> Result<(), ExportError> {
    let (w, h) = (image.width, image.height);
    let dpi = Rational {
        n: (image.dpi * 100.0).round().max(1.0) as u32,
        d: 100,
    };
    macro_rules! write {
        ($colortype:ty, $data:expr) => {{
            let mut tiff = encoder.new_image::<$colortype>(w, h)?;
            tiff.resolution(ResolutionUnit::Inch, dpi);
            tiff.write_data($data)?;
        }};
    }
    match (&image.samples, image.channels) {
        (Samples::Eight(data), 1) => write!(colortype::Gray8, data),
        (Samples::Eight(data), 3) => write!(colortype::RGB8, data),
        (Samples::Sixteen(data), 1) => write!(colortype::Gray16, data),
        (Samples::Sixteen(data), 3) => write!(colortype::RGB16, data),
        (_, channels) => {
            return Err(ExportError(format!("{channels}-channel images")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use tiff::decoder::{Decoder, DecodingResult};

    use super::*;

    fn image(samples: Samples, channels: u8) -> ScanImage {
        ScanImage {
            width: 3,
            height: 2,
            channels,
            samples,
            dpi: 1200.0,
            area: None,
            source: None,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("veriscan-export-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn export_tiff_keeps_16_bit_rgb_samples() {
        let samples: Vec<u16> = (0..18).map(|i| i * 3001 + 7).collect();
        let mut buffer = Cursor::new(Vec::new());
        write_tiff(&image(Samples::Sixteen(samples.clone()), 3), &mut buffer).unwrap();
        buffer.set_position(0);
        let mut decoder = Decoder::new(buffer).unwrap();
        assert_eq!(decoder.dimensions().unwrap(), (3, 2));
        assert_eq!(decoder.colortype().unwrap(), tiff::ColorType::RGB(16));
        let DecodingResult::U16(read) = decoder.read_image().unwrap() else {
            panic!("expected 16-bit samples");
        };
        assert_eq!(read, samples);
    }

    #[test]
    fn export_tiff_keeps_8_bit_gray_samples() {
        let samples = vec![0, 50, 100, 150, 200, 255];
        let mut buffer = Cursor::new(Vec::new());
        write_tiff(&image(Samples::Eight(samples.clone()), 1), &mut buffer).unwrap();
        buffer.set_position(0);
        let mut decoder = Decoder::new(buffer).unwrap();
        assert_eq!(decoder.colortype().unwrap(), tiff::ColorType::Gray(8));
        let DecodingResult::U8(read) = decoder.read_image().unwrap() else {
            panic!("expected 8-bit samples");
        };
        assert_eq!(read, samples);
    }

    #[test]
    fn export_names_avoid_collisions_and_leave_no_staging_files() {
        let dir = scratch("names");
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let picture = image(Samples::Eight(vec![1; 6]), 1);
        let first = save_tiff(&picture, &dir, date).unwrap();
        let second = save_tiff(&picture, &dir, date).unwrap();
        assert_eq!(first.file_name().unwrap(), "VeriScan-2026-12-01-001.tif");
        assert_eq!(second.file_name().unwrap(), "VeriScan-2026-12-01-002.tif");
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["VeriScan-2026-12-01-001.tif", "VeriScan-2026-12-01-002.tif"]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_failure_publishes_nothing() {
        let dir = scratch("failure");
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let bad = image(Samples::Eight(vec![1; 12]), 2);
        assert!(save_tiff(&bad, &dir, date).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }
}
