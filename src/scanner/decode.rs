//! Converts raw SANE frames into interleaved samples.

use super::backend::{FrameFormat, RawFrame};
use super::types::{Samples, ScanError};

/// Decoded pixels before metadata is attached.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub channels: u8,
    pub samples: Samples,
}

/// Decodes gray or RGB single-pass frames and merges three-pass frames.
/// Handles line padding, unknown line counts, and native-endian 16-bit data.
pub fn decode(frames: &[RawFrame]) -> Result<Decoded, ScanError> {
    let first = frames
        .first()
        .ok_or_else(|| ScanError::Protocol("no image data".into()))?;
    let params = first.params;
    if !matches!(params.depth, 8 | 16) {
        return Err(ScanError::Unsupported(format!(
            "{}-bit samples",
            params.depth
        )));
    }
    match params.format {
        FrameFormat::Gray | FrameFormat::Rgb => {
            let channels = if params.format == FrameFormat::Gray {
                1
            } else {
                3
            };
            let (width, height) = dimensions(first)?;
            let samples = collect(first, height, |line, out| {
                extend_samples(line, width * channels, out);
            });
            Ok(Decoded {
                width: width as u32,
                height: height as u32,
                channels: channels as u8,
                samples,
            })
        }
        format if format.is_single_channel() => merge_three_pass(frames),
        FrameFormat::Other(code) => Err(ScanError::Unsupported(format!("frame format {code}"))),
        _ => unreachable!(),
    }
}

fn dimensions(frame: &RawFrame) -> Result<(usize, usize), ScanError> {
    let params = frame.params;
    if params.bytes_per_line == 0 || params.pixels_per_line == 0 {
        return Err(ScanError::Protocol("empty lines".into()));
    }
    let complete = frame.data.len() / params.bytes_per_line;
    let height = params.lines.map_or(complete, |lines| lines.min(complete));
    if height == 0 {
        return Err(ScanError::Protocol("no complete lines".into()));
    }
    Ok((params.pixels_per_line, height))
}

enum Sink<'a> {
    Eight(&'a mut Vec<u8>),
    Sixteen(&'a mut Vec<u16>),
}

fn extend_samples(line: &[u8], count: usize, out: &mut Sink<'_>) {
    match out {
        Sink::Eight(out) => out.extend_from_slice(&line[..count]),
        Sink::Sixteen(out) => out.extend(
            line[..count * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_ne_bytes(*pair)),
        ),
    }
}

fn collect(
    frame: &RawFrame,
    height: usize,
    mut each_line: impl FnMut(&[u8], &mut Sink<'_>),
) -> Samples {
    let bpl = frame.params.bytes_per_line;
    let lines = frame.data.chunks_exact(bpl).take(height);
    if frame.params.depth == 8 {
        let mut out = Vec::new();
        for line in lines {
            each_line(line, &mut Sink::Eight(&mut out));
        }
        Samples::Eight(out)
    } else {
        let mut out = Vec::new();
        for line in lines {
            each_line(line, &mut Sink::Sixteen(&mut out));
        }
        Samples::Sixteen(out)
    }
}

fn merge_three_pass(frames: &[RawFrame]) -> Result<Decoded, ScanError> {
    let mut planes: [Option<&RawFrame>; 3] = [None, None, None];
    for frame in frames {
        let index = match frame.params.format {
            FrameFormat::Red => 0,
            FrameFormat::Green => 1,
            FrameFormat::Blue => 2,
            _ => return Err(ScanError::Protocol("mixed frame formats".into())),
        };
        planes[index] = Some(frame);
    }
    let [Some(r), Some(g), Some(b)] = planes else {
        return Err(ScanError::Protocol("missing colour pass".into()));
    };
    let (width, height) = dimensions(r)?;
    for other in [g, b] {
        let (w, h) = dimensions(other)?;
        if w != width || h < height || other.params.depth != r.params.depth {
            return Err(ScanError::Protocol("colour passes differ".into()));
        }
    }
    let plane = |frame: &RawFrame| {
        collect(frame, height, |line, out| {
            extend_samples(line, width, out);
        })
    };
    let samples = match (plane(r), plane(g), plane(b)) {
        (Samples::Eight(r), Samples::Eight(g), Samples::Eight(b)) => {
            Samples::Eight(interleave(&r, &g, &b))
        }
        (Samples::Sixteen(r), Samples::Sixteen(g), Samples::Sixteen(b)) => {
            Samples::Sixteen(interleave(&r, &g, &b))
        }
        _ => return Err(ScanError::Protocol("colour passes differ".into())),
    };
    Ok(Decoded {
        width: width as u32,
        height: height as u32,
        channels: 3,
        samples,
    })
}

fn interleave<T: Copy>(r: &[T], g: &[T], b: &[T]) -> Vec<T> {
    r.iter()
        .zip(g)
        .zip(b)
        .flat_map(|((r, g), b)| [*r, *g, *b])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::backend::FrameParams;

    fn frame(
        format: FrameFormat,
        depth: u32,
        ppl: usize,
        bpl: usize,
        lines: Option<usize>,
        data: Vec<u8>,
    ) -> RawFrame {
        RawFrame {
            params: FrameParams {
                format,
                last_frame: true,
                bytes_per_line: bpl,
                pixels_per_line: ppl,
                lines,
                depth,
            },
            data,
        }
    }

    #[test]
    fn decodes_8_bit_gray_and_drops_line_padding() {
        let data = vec![1, 2, 0xEE, 3, 4, 0xEE];
        let decoded = decode(&[frame(FrameFormat::Gray, 8, 2, 3, Some(2), data)]).unwrap();
        assert_eq!((decoded.width, decoded.height, decoded.channels), (2, 2, 1));
        assert_eq!(decoded.samples, Samples::Eight(vec![1, 2, 3, 4]));
    }

    #[test]
    fn decodes_16_bit_rgb_in_native_byte_order() {
        let values: [u16; 3] = [0x0102, 0xA0B0, 0xFFFF];
        let data: Vec<u8> = values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let decoded = decode(&[frame(FrameFormat::Rgb, 16, 1, 6, Some(1), data)]).unwrap();
        assert_eq!(decoded.samples, Samples::Sixteen(values.to_vec()));
        assert_eq!(decoded.channels, 3);
    }

    #[test]
    fn unknown_line_count_uses_complete_lines() {
        let data = vec![9; 7];
        let decoded = decode(&[frame(FrameFormat::Gray, 8, 3, 3, None, data)]).unwrap();
        assert_eq!(decoded.height, 2);
    }

    #[test]
    fn merges_three_pass_frames_in_any_order() {
        let frames = [
            frame(FrameFormat::Blue, 8, 2, 2, Some(1), vec![5, 6]),
            frame(FrameFormat::Red, 8, 2, 2, Some(1), vec![1, 2]),
            frame(FrameFormat::Green, 8, 2, 2, Some(1), vec![3, 4]),
        ];
        let decoded = decode(&frames).unwrap();
        assert_eq!(decoded.samples, Samples::Eight(vec![1, 3, 5, 2, 4, 6]));
    }

    #[test]
    fn rejects_lineart_and_missing_passes() {
        assert!(matches!(
            decode(&[frame(FrameFormat::Gray, 1, 8, 1, Some(1), vec![0])]),
            Err(ScanError::Unsupported(_))
        ));
        assert!(matches!(
            decode(&[frame(FrameFormat::Red, 8, 1, 1, Some(1), vec![0])]),
            Err(ScanError::Protocol(_))
        ));
    }
}
