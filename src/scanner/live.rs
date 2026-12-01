//! A bounded display copy of the image rows received so far.

use super::backend::{FrameFormat, RawFrame};

const MAX_SIDE: usize = 768;

#[derive(Debug)]
pub struct LiveScan {
    pub width: usize,
    pub height: usize,
    /// Height including unread rows, or the current height if SANE cannot predict it.
    pub expected_height: usize,
    pub rgb: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Rows<'a> {
    frame: &'a RawFrame,
    count: usize,
    channels: usize,
    bytes_per_sample: usize,
}

impl<'a> Rows<'a> {
    fn new(frame: &'a RawFrame) -> Option<Self> {
        let p = frame.params;
        let bytes_per_sample = match p.depth {
            8 => 1,
            16 => 2,
            _ => return None,
        };
        let channels = match p.format {
            FrameFormat::Rgb => 3,
            FrameFormat::Gray | FrameFormat::Red | FrameFormat::Green | FrameFormat::Blue => 1,
            FrameFormat::Other(_) => return None,
        };
        let width = p.pixels_per_line.checked_mul(channels * bytes_per_sample)?;
        if width == 0 || width > p.bytes_per_line {
            return None;
        }
        let complete = frame.data.len() / p.bytes_per_line;
        let count = p.lines.map_or(complete, |lines| complete.min(lines));
        Some(Self {
            frame,
            count,
            channels,
            bytes_per_sample,
        })
    }

    fn sample(self, x: usize, y: usize, channel: usize) -> u8 {
        let start = y * self.frame.params.bytes_per_line
            + (x * self.channels + channel) * self.bytes_per_sample;
        let bytes = &self.frame.data[start..];
        if self.bytes_per_sample == 1 {
            bytes[0]
        } else {
            (u16::from_ne_bytes([bytes[0], bytes[1]]) >> 8) as u8
        }
    }
}

pub(super) fn sample(frame: &RawFrame, finished: &[RawFrame]) -> Option<LiveScan> {
    let current = Rows::new(frame)?;
    let width = frame.params.pixels_per_line;
    let mut planes = [None; 3];
    if frame.params.format.is_single_channel() {
        for rows in finished.iter().filter_map(Rows::new).chain([current]) {
            let p = rows.frame.params;
            if p.pixels_per_line == width && p.depth == frame.params.depth {
                match p.format {
                    FrameFormat::Red => planes[0] = Some(rows),
                    FrameFormat::Green => planes[1] = Some(rows),
                    FrameFormat::Blue => planes[2] = Some(rows),
                    _ => {}
                }
            }
        }
    }
    let received = planes
        .iter()
        .flatten()
        .map(|rows| rows.count)
        .max()
        .unwrap_or(current.count);
    if received == 0 {
        return None;
    }
    let expected = frame.params.lines.unwrap_or(received).max(received);
    let step = width.max(expected).div_ceil(MAX_SIDE);
    let (out_w, out_h) = (width.div_ceil(step), received.div_ceil(step));
    let mut rgb = Vec::with_capacity(out_w * out_h * 3);
    for y in (0..received).step_by(step) {
        let available = planes.map(|p| p.filter(|rows| y < rows.count));
        let first_plane = available.iter().flatten().next().copied();
        for x in (0..width).step_by(step) {
            let pixel = match first_plane {
                Some(first) => available.map(|p| p.unwrap_or(first).sample(x, y, 0)),
                None if current.channels == 3 => [0, 1, 2].map(|c| current.sample(x, y, c)),
                None => [current.sample(x, y, 0); 3],
            };
            rgb.extend_from_slice(&pixel);
        }
    }
    Some(LiveScan {
        width: out_w,
        height: out_h,
        expected_height: expected.div_ceil(step),
        rgb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::FrameParams;

    fn frame(format: FrameFormat, width: usize, height: Option<usize>, data: Vec<u8>) -> RawFrame {
        RawFrame {
            params: FrameParams {
                format,
                last_frame: !format.is_single_channel(),
                bytes_per_line: width,
                pixels_per_line: width,
                lines: height,
                depth: 8,
            },
            data,
        }
    }

    #[test]
    fn live_scan_uses_complete_rows_and_ignores_padding() {
        let mut gray = frame(FrameFormat::Gray, 2, Some(4), vec![1, 2, 255, 3, 4]);
        gray.params.bytes_per_line = 3;
        let scan = sample(&gray, &[]).unwrap();
        assert_eq!((scan.width, scan.height, scan.expected_height), (2, 1, 4));
        assert_eq!(scan.rgb, [1, 1, 1, 2, 2, 2]);

        let data = [0x1201_u16, 0x3402, 0x5603]
            .into_iter()
            .flat_map(u16::to_ne_bytes)
            .collect();
        let mut rgb = frame(FrameFormat::Rgb, 1, None, data);
        rgb.params.bytes_per_line = 6;
        rgb.params.depth = 16;
        let scan = sample(&rgb, &[]).unwrap();
        assert_eq!((scan.height, scan.expected_height), (1, 1));
        assert_eq!(scan.rgb, [0x12, 0x34, 0x56]);
    }

    #[test]
    fn live_scan_bounds_large_images() {
        let width = 2000;
        let height = 3000;
        let gray = frame(FrameFormat::Gray, width, Some(height), vec![42; width * 6]);
        let scan = sample(&gray, &[]).unwrap();
        assert_eq!(
            (scan.width, scan.height, scan.expected_height),
            (500, 2, 750)
        );
        assert_eq!(scan.rgb.len(), 500 * 2 * 3);
        assert!(scan.rgb.iter().all(|sample| *sample == 42));
    }

    #[test]
    fn live_scan_combines_colour_passes_as_rows_arrive() {
        use FrameFormat::{Blue, Green, Red};
        let blue = frame(Blue, 1, Some(2), vec![10, 20]);
        assert_eq!(sample(&blue, &[]).unwrap().rgb, [10, 10, 10, 20, 20, 20]);
        let red = frame(Red, 1, Some(2), vec![30]);
        assert_eq!(
            sample(&red, std::slice::from_ref(&blue)).unwrap().rgb,
            [30, 30, 10, 20, 20, 20]
        );
        let green = frame(Green, 1, Some(2), vec![40, 50]);
        assert_eq!(
            sample(&green, &[blue, red]).unwrap().rgb,
            [30, 40, 10, 50, 50, 20]
        );
    }
}
