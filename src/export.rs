//! Writing captures to disk: TIFF, PNG, JPEG, and one ordered PDF per
//! session, staged and published without overwriting anything.

use std::fmt;
use std::fs::{self, File};
use std::io::{BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use tiff::encoder::{Rational, TiffEncoder, TiffKind, colortype};
use tiff::tags::ResolutionUnit;

use crate::color::Adjustments;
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
    next_name(dir, &format!("VeriScan-{date}"), extension, true)
}

/// The first unused name in `dir`. With `numbering`, always appends `-NNN`.
/// Without `numbering`, uses `{prefix}.{extension}` when free and falls back
/// to `{prefix}-001.{extension}`, `{prefix}-002.{extension}`, ... on collision.
pub fn next_name(dir: &Path, prefix: &str, extension: &str, numbering: bool) -> PathBuf {
    if !numbering {
        let exact = dir.join(format!("{prefix}.{extension}"));
        if !exact.exists() {
            return exact;
        }
    }
    (1..)
        .map(|n| dir.join(format!("{prefix}-{n:03}.{extension}")))
        .find(|path| !path.exists())
        .expect("an unused name")
}

/// Saves `image` as a TIFF in `dir` under the next automatic name and
/// returns the path.
pub fn save_tiff(image: &ScanImage, dir: &Path, date: NaiveDate) -> Result<PathBuf, ExportError> {
    save_as(dir, &format!("VeriScan-{date}"), "tif", true, |file| {
        write_tiff(image, file)
    })
}

/// Writes a new file in `dir`, retrying with the next name if another file
/// takes the path first.
fn save_as(
    dir: &Path,
    prefix: &str,
    extension: &str,
    numbering: bool,
    mut write: impl FnMut(&mut BufWriter<File>) -> Result<(), ExportError>,
) -> Result<PathBuf, ExportError> {
    fs::create_dir_all(dir)?;
    loop {
        let path = next_name(dir, prefix, extension, numbering);
        match publish(&path, &mut write) {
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
    write: &mut impl FnMut(&mut BufWriter<File>) -> Result<(), ExportError>,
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

// ----- settings ---------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Tiff,
    /// The acquired samples, without colour adjustments.
    UnadjustedTiff,
    Png,
    Jpeg,
    Pdf,
}

impl Format {
    pub const ALL: [Format; 5] = [
        Format::Tiff,
        Format::UnadjustedTiff,
        Format::Png,
        Format::Jpeg,
        Format::Pdf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Format::Tiff => "TIFF",
            Format::UnadjustedTiff => "Unadjusted TIFF",
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
            Format::Pdf => "PDF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Tiff | Format::UnadjustedTiff => "tif",
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Pdf => "pdf",
        }
    }

    /// JPEG and PDF store 8 bits per channel.
    pub fn eight_bit_only(self) -> bool {
        matches!(self, Format::Jpeg | Format::Pdf)
    }

    /// PDF always holds the whole session as one document.
    pub fn whole_session(self) -> bool {
        self == Format::Pdf
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Scope {
    #[default]
    Selected,
    All,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Selected => "Selected item",
            Scope::All => "All items",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Naming {
    /// `VeriScan-DATE` (plus `-NNN` when numbering is on).
    #[default]
    Automatic,
    /// `{prefix}` (plus `-NNN` when numbering is on).
    Custom(String),
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    pub format: Format,
    pub scope: Scope,
    /// A single folder name under the base folder.
    pub subfolder: Option<String>,
    pub naming: Naming,
    #[serde(default = "default_true")]
    pub numbering: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            format: Format::default(),
            scope: Scope::default(),
            subfolder: None,
            naming: Naming::default(),
            numbering: true,
        }
    }
}

/// A name that is one plain path component.
fn check_component(name: &str, what: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(format!("Enter a {what}."));
    }
    if trimmed != name {
        return Err(format!("The {what} cannot start or end with spaces."));
    }
    if name == "." || name == ".." || name.starts_with('.') {
        return Err(format!("The {what} cannot start with a dot."));
    }
    if name.contains(['/', '\\', '\0']) {
        return Err(format!(
            "The {what} must be a single name, without slashes."
        ));
    }
    if name.len() > 200 {
        return Err(format!("The {what} is too long."));
    }
    Ok(())
}

impl ExportSettings {
    /// Checks the subfolder and custom name.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(sub) = &self.subfolder {
            check_component(sub, "subfolder name")?;
        }
        if let Naming::Custom(prefix) = &self.naming {
            check_component(prefix, "file name")?;
        }
        Ok(())
    }

    pub fn folder(&self, base: &Path) -> PathBuf {
        match &self.subfolder {
            Some(sub) => base.join(sub),
            None => base.to_path_buf(),
        }
    }

    pub fn prefix(&self, date: NaiveDate) -> String {
        match &self.naming {
            Naming::Automatic => format!("VeriScan-{date}"),
            Naming::Custom(prefix) => prefix.clone(),
        }
    }

    /// The name the next file would get, for the Output preview.
    pub fn preview_name(&self, base: &Path, date: NaiveDate) -> Option<PathBuf> {
        self.validate().ok()?;
        Some(next_name(
            &self.folder(base),
            &self.prefix(date),
            self.format.extension(),
            self.numbering,
        ))
    }

    /// What this format does to the items' samples, for Output.
    pub fn constraint(&self, has_16_bit: bool) -> Option<String> {
        match self.format {
            Format::Jpeg | Format::Pdf if has_16_bit => Some(format!(
                "{} stores 8 bits per channel: 16-bit items are converted when exported.",
                self.format.label()
            )),
            Format::Tiff | Format::Png if has_16_bit => {
                Some("16-bit samples are kept, with colour adjustments applied.".into())
            }
            Format::UnadjustedTiff => {
                Some("Writes the acquired samples. Colour adjustments are not applied.".into())
            }
            _ => None,
        }
    }
}

// ----- batch -------------------------------------------------------------------

/// One session item to export: its original and its adjustments.
#[derive(Clone)]
pub struct Item {
    pub id: u64,
    pub image: Arc<ScanImage>,
    pub adjust: Adjustments,
}

#[derive(Debug, Default)]
pub struct BatchReport {
    /// Item IDs and the file that holds each one. A PDF maps every item to
    /// the same file.
    pub saved: Vec<(u64, PathBuf)>,
    /// Distinct files written, in order.
    pub files: Vec<PathBuf>,
    pub failure: Option<String>,
    pub total_files: usize,
}

/// The image as it will be written: adjusted at full precision unless the
/// format is unadjusted, then reduced to 8 bits when the format needs it.
pub fn prepare(item: &Item, format: Format) -> ScanImage {
    let image = if format == Format::UnadjustedTiff {
        (*item.image).clone()
    } else {
        item.adjust
            .pipeline_for(item.image.channels)
            .apply(&item.image)
    };
    if format.eight_bit_only() {
        to_eight_bit(image)
    } else {
        image
    }
}

pub fn to_eight_bit(image: ScanImage) -> ScanImage {
    match image.samples {
        Samples::Eight(_) => image,
        Samples::Sixteen(data) => ScanImage {
            samples: Samples::Eight(
                data.iter()
                    .map(|v| ((u32::from(*v) * 255 + 32767) / 65535) as u8)
                    .collect(),
            ),
            ..image
        },
    }
}

/// Exports `items` (already chosen by scope, in session order) into
/// `settings.folder(base)`. Calls `progress(done, total)` after each file.
/// Stops at the first failure and reports what was saved before it.
pub fn run(
    items: &[Item],
    settings: &ExportSettings,
    base: &Path,
    date: NaiveDate,
    mut progress: impl FnMut(usize, usize),
) -> BatchReport {
    let mut report = BatchReport::default();
    if let Err(error) = settings.validate() {
        report.failure = Some(error);
        return report;
    }
    if items.is_empty() {
        report.failure = Some("There is nothing to export.".into());
        return report;
    }
    let dir = settings.folder(base);
    let prefix = settings.prefix(date);
    let format = settings.format;
    if format == Format::Pdf {
        report.total_files = 1;
        match save_as(&dir, &prefix, "pdf", settings.numbering, |file| {
            write_pdf(items, file)
        }) {
            Ok(path) => {
                report.saved = items.iter().map(|i| (i.id, path.clone())).collect();
                report.files.push(path);
                progress(1, 1);
            }
            Err(error) => report.failure = Some(format!("the PDF: {error}")),
        }
        return report;
    }
    report.total_files = items.len();
    for (index, item) in items.iter().enumerate() {
        let image = prepare(item, format);
        let result = save_as(
            &dir,
            &prefix,
            format.extension(),
            settings.numbering,
            |file| match format {
                Format::Tiff | Format::UnadjustedTiff => write_tiff(&image, file),
                Format::Png => write_png(&image, file),
                Format::Jpeg => write_jpeg(&image, file),
                Format::Pdf => unreachable!(),
            },
        );
        match result {
            Ok(path) => {
                report.saved.push((item.id, path.clone()));
                report.files.push(path);
                progress(index + 1, items.len());
            }
            Err(error) => {
                report.failure = Some(format!("item {}: {error}", index + 1));
                break;
            }
        }
    }
    report
}

// ----- PNG and JPEG ------------------------------------------------------------

fn dots_per_metre(dpi: f64) -> u32 {
    (dpi / 0.0254).round().max(1.0) as u32
}

pub fn write_png<W: Write>(image: &ScanImage, writer: W) -> Result<(), ExportError> {
    let mut encoder = png::Encoder::new(writer, image.width, image.height);
    encoder.set_color(match image.channels {
        1 => png::ColorType::Grayscale,
        3 => png::ColorType::Rgb,
        n => return Err(ExportError(format!("{n}-channel images"))),
    });
    let ppm = dots_per_metre(image.dpi);
    encoder.set_pixel_dims(Some(png::PixelDimensions {
        xppu: ppm,
        yppu: ppm,
        unit: png::Unit::Meter,
    }));
    let bytes: Vec<u8> = match &image.samples {
        Samples::Eight(data) => {
            encoder.set_depth(png::BitDepth::Eight);
            data.clone()
        }
        Samples::Sixteen(data) => {
            encoder.set_depth(png::BitDepth::Sixteen);
            data.iter().flat_map(|v| v.to_be_bytes()).collect()
        }
    };
    let mut png = encoder
        .write_header()
        .map_err(|e| ExportError(e.to_string()))?;
    png.write_image_data(&bytes)
        .map_err(|e| ExportError(e.to_string()))?;
    png.finish().map_err(|e| ExportError(e.to_string()))
}

pub const JPEG_QUALITY: u8 = 92;

pub fn write_jpeg<W: Write>(image: &ScanImage, writer: W) -> Result<(), ExportError> {
    let image = to_eight_bit(image.clone());
    let Samples::Eight(data) = &image.samples else {
        unreachable!()
    };
    let (w, h) = (
        u16::try_from(image.width)
            .map_err(|_| ExportError("JPEG is limited to 65 535 pixels per side".into()))?,
        u16::try_from(image.height)
            .map_err(|_| ExportError("JPEG is limited to 65 535 pixels per side".into()))?,
    );
    let colour = match image.channels {
        1 => jpeg_encoder::ColorType::Luma,
        3 => jpeg_encoder::ColorType::Rgb,
        n => return Err(ExportError(format!("{n}-channel images"))),
    };
    let mut encoder = jpeg_encoder::Encoder::new(writer, JPEG_QUALITY);
    let dpi = image.dpi.round().clamp(1.0, 65535.0) as u16;
    encoder.set_density(jpeg_encoder::Density::Inch { x: dpi, y: dpi });
    encoder
        .encode(data, w, h, colour)
        .map_err(|e| ExportError(e.to_string()))
}

// ----- PDF -----------------------------------------------------------------------

/// Counts bytes written, for the PDF cross-reference table.
struct Counting<W> {
    inner: W,
    written: u64,
}

impl<W: Write> Write for Counting<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Page size in points (1/72 inch) from pixels and dpi.
pub fn page_points(image: &ScanImage) -> (f64, f64) {
    let dpi = if image.dpi > 0.0 { image.dpi } else { 72.0 };
    (
        f64::from(image.width) * 72.0 / dpi,
        f64::from(image.height) * 72.0 / dpi,
    )
}

/// One page per item, in order, each image at its own size and dpi.
pub fn write_pdf<W: Write>(items: &[Item], writer: W) -> Result<(), ExportError> {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    let mut out = Counting {
        inner: writer,
        written: 0,
    };
    let mut offsets: Vec<u64> = Vec::new();
    let n = items.len();
    // Objects: 1 catalog, 2 pages, then per page: page, contents, image.
    let page_id = |i: usize| 3 + 3 * i;
    out.write_all(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
    let object =
        |out: &mut Counting<W>, offsets: &mut Vec<u64>, body: &[u8]| -> std::io::Result<()> {
            offsets.push(out.written);
            let id = offsets.len();
            writeln!(out, "{id} 0 obj")?;
            out.write_all(body)?;
            out.write_all(b"\nendobj\n")
        };
    object(&mut out, &mut offsets, b"<< /Type /Catalog /Pages 2 0 R >>")?;
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", page_id(i))).collect();
    object(
        &mut out,
        &mut offsets,
        format!("<< /Type /Pages /Count {n} /Kids [{}] >>", kids.join(" ")).as_bytes(),
    )?;
    for (i, item) in items.iter().enumerate() {
        let image = prepare(item, Format::Pdf);
        let Samples::Eight(data) = &image.samples else {
            unreachable!()
        };
        let (w, h) = page_points(&image);
        let space = match image.channels {
            1 => "/DeviceGray",
            3 => "/DeviceRGB",
            c => return Err(ExportError(format!("{c}-channel images"))),
        };
        let page = page_id(i);
        object(
            &mut out,
            &mut offsets,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.3} {h:.3}] /Resources << /XObject << /Im{i} {} 0 R >> >> /Contents {} 0 R >>",
                page + 2,
                page + 1
            )
            .as_bytes(),
        )?;
        let content = format!("q {w:.3} 0 0 {h:.3} 0 0 cm /Im{i} Do Q");
        object(
            &mut out,
            &mut offsets,
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            )
            .as_bytes(),
        )?;
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::default());
        zlib.write_all(data)?;
        let compressed = zlib.finish()?;
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {space} /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            image.width,
            image.height,
            compressed.len()
        )
        .into_bytes();
        body.extend_from_slice(&compressed);
        body.extend_from_slice(b"\nendstream");
        object(&mut out, &mut offsets, &body)?;
    }
    let xref = out.written;
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1)?;
    for offset in &offsets {
        writeln!(out, "{offset:010} 00000 n ")?;
    }
    write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len() + 1
    )?;
    out.flush()?;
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

    fn item(id: u64, samples: Samples, channels: u8, width: u32, dpi: f64) -> Item {
        let height = (samples_len(&samples) / (width as usize * usize::from(channels))) as u32;
        Item {
            id,
            image: Arc::new(ScanImage {
                width,
                height,
                channels,
                samples,
                dpi,
                area: None,
                source: None,
            }),
            adjust: Adjustments::default(),
        }
    }

    fn samples_len(samples: &Samples) -> usize {
        match samples {
            Samples::Eight(d) => d.len(),
            Samples::Sixteen(d) => d.len(),
        }
    }

    fn date() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()
    }

    #[test]
    fn export_png_keeps_16_bit_and_dpi() {
        let samples: Vec<u16> = (0..18).map(|i| i * 3001 + 7).collect();
        let mut bytes = Vec::new();
        write_png(&image(Samples::Sixteen(samples.clone()), 3), &mut bytes).unwrap();
        let decoder = png::Decoder::new(Cursor::new(bytes));
        let mut reader = decoder.read_info().unwrap();
        let info = reader.info().clone();
        assert_eq!((info.width, info.height), (3, 2));
        assert_eq!(info.bit_depth, png::BitDepth::Sixteen);
        assert_eq!(info.color_type, png::ColorType::Rgb);
        assert_eq!(info.pixel_dims.unwrap().xppu, dots_per_metre(1200.0));
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut buf).unwrap();
        let read: Vec<u16> = buf
            .chunks(2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(read, samples);
    }

    #[test]
    fn export_unadjusted_tiff_preserves_samples_and_tiff_applies_colour() {
        let dir = scratch("unadjusted");
        let samples: Vec<u16> = (0..18).map(|i| i * 3001 + 7).collect();
        let mut it = item(1, Samples::Sixteen(samples.clone()), 3, 3, 1200.0);
        it.adjust.gamma = 2.2;
        let read = |path: &Path| {
            let mut decoder = Decoder::new(File::open(path).unwrap()).unwrap();
            let DecodingResult::U16(read) = decoder.read_image().unwrap() else {
                panic!("16-bit")
            };
            read
        };
        for (format, same) in [(Format::UnadjustedTiff, true), (Format::Tiff, false)] {
            let settings = ExportSettings {
                format,
                ..Default::default()
            };
            let report = run(
                std::slice::from_ref(&it),
                &settings,
                &dir,
                date(),
                |_, _| {},
            );
            assert!(report.failure.is_none(), "{:?}", report.failure);
            let got = read(&report.files[0]);
            assert_eq!(got == samples, same, "{format:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_jpeg_is_8_bit() {
        let mut bytes = Vec::new();
        let picture = image(Samples::Sixteen(vec![40000; 18]), 3);
        write_jpeg(&picture, &mut bytes).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        assert!(bytes.windows(4).any(|w| w == b"JFIF"));
    }

    #[test]
    fn export_pdf_pages_follow_order_and_dpi() {
        let items = vec![
            item(
                7,
                Samples::Sixteen(vec![1000; 300 * 150 * 3]),
                3,
                300,
                300.0,
            ),
            item(3, Samples::Eight(vec![9; 120 * 60]), 1, 120, 60.0),
        ];
        let mut bytes = Vec::new();
        write_pdf(&items, &mut bytes).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("/Count 2 /Kids [3 0 R 6 0 R]"));
        let boxes: Vec<&str> = text
            .match_indices("/MediaBox [")
            .map(|(i, _)| &text[i + 11..i + 40])
            .collect();
        // 300 px at 300 dpi = 72 pt; 120 px at 60 dpi = 144 pt.
        assert!(boxes[0].starts_with("0 0 72.000 36.000"), "{}", boxes[0]);
        assert!(boxes[1].starts_with("0 0 144.000 72.000"), "{}", boxes[1]);
        let widths: Vec<&str> = text
            .match_indices("/Width ")
            .map(|(i, _)| &text[i + 7..i + 10])
            .collect();
        assert_eq!(widths, ["300", "120"]);
        // The xref offsets point at the objects (checked on raw bytes).
        let at = |offset: usize, prefix: &str| bytes[offset..].starts_with(prefix.as_bytes());
        let tail = &bytes[bytes.len() - 40..];
        let tail = std::str::from_utf8(tail).unwrap();
        let start: usize = tail[tail.find("startxref\n").unwrap() + 10..]
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(at(start, "xref"));
        let table = std::str::from_utf8(&bytes[start..]).unwrap();
        for (n, line) in table.lines().skip(3).take(8).enumerate() {
            let offset: usize = line[..10].parse().unwrap();
            assert!(at(offset, &format!("{} 0 obj", n + 1)), "object {}", n + 1);
        }
    }

    #[test]
    fn export_batch_writes_in_order_into_subfolder_with_custom_names() {
        let dir = scratch("batch");
        let items: Vec<Item> = (1..=3)
            .map(|id| item(id, Samples::Eight(vec![id as u8; 6]), 1, 3, 300.0))
            .collect();
        let settings = ExportSettings {
            format: Format::Png,
            scope: Scope::All,
            subfolder: Some("exports".into()),
            naming: Naming::Custom("roll-12".into()),
            ..Default::default()
        };
        let mut seen = Vec::new();
        let report = run(&items, &settings, &dir, date(), |done, total| {
            seen.push((done, total))
        });
        assert!(report.failure.is_none());
        assert_eq!(seen, [(1, 3), (2, 3), (3, 3)]);
        let names: Vec<_> = report
            .files
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                PathBuf::from("exports/roll-12-001.png"),
                "exports/roll-12-002.png".into(),
                "exports/roll-12-003.png".into()
            ]
        );
        assert_eq!(
            report.saved.iter().map(|s| s.0).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        // A second export never overwrites.
        let again = run(&items[..1], &settings, &dir, date(), |_, _| {});
        assert!(again.files[0].ends_with("roll-12-004.png"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_batch_reports_saved_files_before_a_failure() {
        let dir = scratch("partial");
        let mut items: Vec<Item> = (1..=3)
            .map(|id| item(id, Samples::Eight(vec![1; 6]), 1, 3, 300.0))
            .collect();
        // A 2-channel image cannot be written.
        items[1] = item(2, Samples::Eight(vec![1; 12]), 2, 3, 300.0);
        let report = run(
            &items,
            &ExportSettings {
                scope: Scope::All,
                ..Default::default()
            },
            &dir,
            date(),
            |_, _| {},
        );
        assert_eq!(report.saved.len(), 1);
        assert!(report.failure.as_deref().unwrap().starts_with("item 2"));
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            1,
            "no partial or staging files"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_subfolder_and_names_are_single_components() {
        for bad in ["", " x", "a/b", "..", ".hidden", "a\\b"] {
            let settings = ExportSettings {
                subfolder: Some(bad.into()),
                ..Default::default()
            };
            assert!(settings.validate().is_err(), "{bad:?}");
        }
        let custom = ExportSettings {
            naming: Naming::Custom("../x".into()),
            ..Default::default()
        };
        assert!(custom.validate().is_err());
        let ok = ExportSettings {
            subfolder: Some("exports".into()),
            ..Default::default()
        };
        assert!(ok.validate().is_ok());
        let dir = scratch("invalid");
        let report = run(
            &[item(1, Samples::Eight(vec![1; 6]), 1, 3, 300.0)],
            &custom,
            &dir,
            date(),
            |_, _| {},
        );
        assert!(report.failure.is_some() && !dir.exists());
    }

    #[test]
    fn export_constraints_explain_conversions() {
        let jpeg = ExportSettings {
            format: Format::Jpeg,
            ..Default::default()
        };
        assert!(jpeg.constraint(true).unwrap().contains("8 bits"));
        assert!(jpeg.constraint(false).is_none());
        let raw = ExportSettings {
            format: Format::UnadjustedTiff,
            ..Default::default()
        };
        assert!(raw.constraint(false).unwrap().contains("not applied"));
    }

    #[test]
    fn export_without_numbering_uses_exact_name_then_falls_back_to_001() {
        let dir = scratch("unnumbered");
        let items: Vec<Item> = (1..=3)
            .map(|id| item(id, Samples::Eight(vec![id as u8; 6]), 1, 3, 300.0))
            .collect();
        let custom = ExportSettings {
            format: Format::Tiff,
            scope: Scope::All,
            naming: Naming::Custom("test-name".into()),
            numbering: false,
            ..Default::default()
        };
        assert_eq!(
            custom.preview_name(&dir, date()),
            Some(dir.join("test-name.tif"))
        );
        let report = run(&items, &custom, &dir, date(), |_, _| {});
        assert!(report.failure.is_none());
        let names: Vec<_> = report
            .files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["test-name.tif", "test-name-001.tif", "test-name-002.tif"]
        );
        // Preview reflects the next unused fallback name once the exact name is taken.
        assert_eq!(
            custom.preview_name(&dir, date()),
            Some(dir.join("test-name-003.tif"))
        );

        // Automatic naming also honours numbering off, with the same collision fallback.
        let auto = ExportSettings {
            format: Format::Png,
            scope: Scope::All,
            naming: Naming::Automatic,
            numbering: false,
            ..Default::default()
        };
        assert_eq!(
            auto.preview_name(&dir, date()),
            Some(dir.join("VeriScan-2026-12-01.png"))
        );
        let report = run(&items[..2], &auto, &dir, date(), |_, _| {});
        let names: Vec<_> = report
            .files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["VeriScan-2026-12-01.png", "VeriScan-2026-12-01-001.png"]
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_settings_without_numbering_field_default_to_numbered() {
        let old =
            r#"{"format":"Tiff","scope":"Selected","subfolder":null,"naming":{"Custom":"scan"}}"#;
        let loaded: ExportSettings = serde_json::from_str(old).unwrap();
        assert!(loaded.numbering);
        assert_eq!(loaded.naming, Naming::Custom("scan".into()));
    }
}

#[cfg(test)]
#[test]
#[ignore = "writes a sample PDF to VERISCAN_PDF_OUT for external checking"]
fn export_pdf_sample_for_external_tools() {
    let out = std::env::var_os("VERISCAN_PDF_OUT").expect("set VERISCAN_PDF_OUT");
    let gradient: Vec<u16> = (0..200 * 100)
        .flat_map(|i| {
            let v = ((i % 200) * 327) as u16;
            [v, 65535 - v, v / 2]
        })
        .collect();
    let items = vec![
        Item {
            id: 1,
            image: Arc::new(ScanImage {
                width: 200,
                height: 100,
                channels: 3,
                samples: Samples::Sixteen(gradient),
                dpi: 100.0,
                area: None,
                source: None,
            }),
            adjust: Adjustments::default(),
        },
        Item {
            id: 2,
            image: Arc::new(ScanImage {
                width: 50,
                height: 80,
                channels: 1,
                samples: Samples::Eight((0..4000).map(|i| (i % 251) as u8).collect()),
                dpi: 25.0,
                area: None,
                source: None,
            }),
            adjust: Adjustments::default(),
        },
    ];
    write_pdf(&items, File::create(out).unwrap()).unwrap();
}
