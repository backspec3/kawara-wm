//! Decoding PNG and JPEG files into straight RGBA pixels.

use std::{fs::File, io::BufReader, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    /// Straight (not premultiplied) RGBA, row-major.
    pub pixels: Vec<u8>,
}

const MAX_PIXELS: u64 = 64 * 1024 * 1024;

pub fn load(path: &Path) -> Result<Rgba, String> {
    let lower = path.to_string_lossy().to_lowercase();
    let result = if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        load_jpeg(path)
    } else {
        load_png(path)
    };
    result.map_err(|error| format!("{}: {error}", path.display()))
}

fn load_png(path: &Path) -> Result<Rgba, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let info = reader.info();
    if u64::from(info.width) * u64::from(info.height) > MAX_PIXELS {
        return Err("image is too large".into());
    }
    let mut buffer = vec![0; reader.output_buffer_size().ok_or("image is too large")?];
    let frame = reader
        .next_frame(&mut buffer)
        .map_err(|error| error.to_string())?;
    let data = &buffer[..frame.buffer_size()];
    let pixels = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::Indexed => return Err("unexpanded palette image".into()),
    };
    Ok(Rgba {
        width: frame.width,
        height: frame.height,
        pixels,
    })
}

fn load_jpeg(path: &Path) -> Result<Rgba, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(file));
    let data = decoder.decode().map_err(|error| error.to_string())?;
    let info = decoder.info().ok_or("missing JPEG header")?;
    if u64::from(info.width) * u64::from(info.height) > MAX_PIXELS {
        return Err("image is too large".into());
    }
    let pixels = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        jpeg_decoder::PixelFormat::L8 => data.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        jpeg_decoder::PixelFormat::L16 => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], 255])
            .collect(),
        jpeg_decoder::PixelFormat::CMYK32 => data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let k = u16::from(255 - p[3]);
                let channel = |c: u8| ((u16::from(255 - c) * k) / 255) as u8;
                [channel(p[0]), channel(p[1]), channel(p[2]), 255]
            })
            .collect(),
    };
    Ok(Rgba {
        width: u32::from(info.width),
        height: u32::from(info.height),
        pixels,
    })
}

impl Rgba {
    /// Converts ARGB32 in network byte order, as used by StatusNotifierItem pixmaps.
    pub fn from_argb_be(width: u32, height: u32, data: &[u8]) -> Option<Self> {
        let expected = width as usize * height as usize * 4;
        if width == 0 || height == 0 || data.len() < expected {
            return None;
        }
        let pixels = data[..expected]
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[1], p[2], p[3], p[0]])
            .collect();
        Some(Self {
            width,
            height,
            pixels,
        })
    }

    /// Area-averaging resize; good for both shrinking icons and wallpapers.
    pub fn resize(&self, width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return self.clone();
        }
        let mut pixels = vec![0; width as usize * height as usize * 4];
        let sx = self.width as f32 / width as f32;
        let sy = self.height as f32 / height as f32;
        for y in 0..height {
            let y0 = (y as f32 * sy) as u32;
            let y1 = (((y + 1) as f32 * sy).ceil() as u32).clamp(y0 + 1, self.height);
            for x in 0..width {
                let x0 = (x as f32 * sx) as u32;
                let x1 = (((x + 1) as f32 * sx).ceil() as u32).clamp(x0 + 1, self.width);
                let mut sum = [0u64; 4];
                let mut count = 0u64;
                // Sample at most an 8×8 grid of the source block to bound the cost.
                let step_y = ((y1 - y0) / 8).max(1);
                let step_x = ((x1 - x0) / 8).max(1);
                let mut yy = y0;
                while yy < y1 {
                    let mut xx = x0;
                    while xx < x1 {
                        let i = (yy as usize * self.width as usize + xx as usize) * 4;
                        let alpha = u64::from(self.pixels[i + 3]);
                        sum[0] += u64::from(self.pixels[i]) * alpha;
                        sum[1] += u64::from(self.pixels[i + 1]) * alpha;
                        sum[2] += u64::from(self.pixels[i + 2]) * alpha;
                        sum[3] += alpha;
                        count += 1;
                        xx += step_x;
                    }
                    yy += step_y;
                }
                let o = (y as usize * width as usize + x as usize) * 4;
                if let Some(average) = sum[0].checked_div(sum[3]) {
                    pixels[o] = average as u8;
                    pixels[o + 1] = (sum[1] / sum[3]) as u8;
                    pixels[o + 2] = (sum[2] / sum[3]) as u8;
                    pixels[o + 3] = (sum[3] / count) as u8;
                }
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_argb_and_resizes() {
        let image = Rgba::from_argb_be(1, 1, &[255, 10, 20, 30]).unwrap();
        assert_eq!(image.pixels, [10, 20, 30, 255]);
        let big = Rgba {
            width: 4,
            height: 4,
            pixels: [200, 100, 50, 255].repeat(16),
        };
        let small = big.resize(2, 2);
        assert_eq!(small.pixels, [200, 100, 50, 255].repeat(4));
        assert!(Rgba::from_argb_be(2, 2, &[0; 4]).is_none());
    }
}
