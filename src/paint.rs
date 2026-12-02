use fontdue::{Font, FontSettings};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub type Color = u32;

pub struct Fonts {
    primary: Font,
    fallback: Option<Font>,
}

pub fn load_font() -> Result<Fonts, String> {
    let japanese = match_font("Noto Sans JP,Noto Sans CJK JP,sans-serif:lang=ja:charset=3042").ok();
    let custom = env::var_os("KAWARAWM_FONT").map(|path| (PathBuf::from(path), 0));
    let primary = match custom {
        Some(font) => font,
        None => match_font(if crate::locale::japanese() {
            "Noto Sans JP,Noto Sans CJK JP,sans-serif:lang=ja"
        } else {
            "sans-serif"
        })?,
    };
    let fallback = japanese
        .filter(|font| *font != primary)
        .and_then(|(path, index)| load_face(&path, index).ok())
        .filter(|font| font.has_glyph('あ'));
    Ok(Fonts {
        primary: load_face(&primary.0, primary.1)?,
        fallback,
    })
}

fn match_font(pattern: &str) -> Result<(PathBuf, u32), String> {
    let result = Command::new("fc-match")
        .args(["-f", "%{file}\n%{index}\n", pattern])
        .output()
        .map_err(|error| format!("could not run fc-match: {error}"))?;
    let output = String::from_utf8_lossy(&result.stdout);
    let mut lines = output.lines();
    let path = lines
        .next()
        .filter(|path| !path.is_empty())
        .ok_or("no matching font found")?;
    let index = lines
        .next()
        .and_then(|index| index.parse::<u32>().ok())
        .unwrap_or(0);
    Ok((path.into(), index & 0xffff))
}

fn load_face(path: &Path, collection_index: u32) -> Result<Font, String> {
    let bytes = fs::read(path).map_err(|error| format!("could not read font: {error}"))?;
    Font::from_bytes(
        bytes,
        FontSettings {
            collection_index,
            ..FontSettings::default()
        },
    )
    .map_err(str::to_owned)
}

pub struct Canvas {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
    scale: i32,
}

impl Canvas {
    pub fn new(width: i32, height: i32, scale: i32, color: Color) -> Self {
        let width = width * scale;
        let height = height * scale;
        let color = (0xff000000 | color).to_ne_bytes();
        Self {
            width,
            height,
            pixels: color.repeat((width * height) as usize),
            scale,
        }
    }

    fn pixel(&mut self, x: i32, y: i32, color: Color, alpha: u8) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height || alpha == 0 {
            return;
        }
        let i = ((y * self.width + x) * 4) as usize;
        let channels = (0xff000000 | color).to_ne_bytes();
        let alpha = u32::from(alpha);
        for (base, overlay) in self.pixels[i..i + 4].iter_mut().zip(channels) {
            *base = ((u32::from(*base) * (255 - alpha) + u32::from(overlay) * alpha) / 255) as u8;
        }
    }

    pub fn rect(&mut self, (x, y, w, h): (i32, i32, i32, i32), color: Color) {
        let color = (0xff000000 | color).to_ne_bytes();
        let from_x = (x * self.scale).clamp(0, self.width);
        let to_x = ((x + w) * self.scale).clamp(from_x, self.width);
        let from_y = (y * self.scale).clamp(0, self.height);
        let to_y = ((y + h) * self.scale).clamp(from_y, self.height);
        for row in from_y..to_y {
            let start = ((row * self.width + from_x) * 4) as usize;
            let end = ((row * self.width + to_x) * 4) as usize;
            for pixel in self.pixels[start..end].as_chunks_mut::<4>().0 {
                *pixel = color;
            }
        }
    }

    pub fn rounded(&mut self, (x, y, w, h): (i32, i32, i32, i32), radius: i32, color: Color) {
        let radius = radius.min(w / 2).min(h / 2).max(0);
        self.rect((x, y + radius, w, h - 2 * radius), color);
        for row in 0..radius {
            let gap = radius
                - ((radius * radius - (radius - row) * (radius - row)) as f32)
                    .sqrt()
                    .round() as i32;
            self.rect((x + gap, y + row, w - 2 * gap, 1), color);
            self.rect((x + gap, y + h - row - 1, w - 2 * gap, 1), color);
        }
    }

    pub fn text(
        &mut self,
        fonts: &Fonts,
        text: &str,
        (x, baseline, limit): (i32, i32, i32),
        size: f32,
        color: Color,
    ) {
        let mut x = (x * self.scale) as f32;
        let baseline = baseline * self.scale;
        let limit = (limit * self.scale) as f32;
        let size = size * self.scale as f32;
        for c in text.chars().filter(|c| !c.is_control()) {
            let font = fonts
                .fallback
                .as_ref()
                .filter(|font| !fonts.primary.has_glyph(c) && font.has_glyph(c))
                .unwrap_or(&fonts.primary);
            let (metrics, bitmap) = font.rasterize(c, size);
            if x + metrics.advance_width > limit {
                break;
            }
            let left = x.round() as i32 + metrics.xmin;
            let top = baseline - metrics.ymin - metrics.height as i32;
            for (i, coverage) in bitmap.into_iter().enumerate() {
                self.pixel(
                    left + (i % metrics.width) as i32,
                    top + (i / metrics.width) as i32,
                    color,
                    coverage,
                );
            }
            x += metrics.advance_width;
        }
    }
}

pub fn background() -> Canvas {
    let mut image = Canvas::new(288, 164, 1, 0x101927);
    for y in 0..image.height {
        for x in 0..image.width {
            let u = x as f32 / image.width as f32;
            let v = y as f32 / image.height as f32;
            let glow =
                (1.0 - ((u - 0.75).powi(2) * 2.0 + (v - 0.35).powi(2) * 2.5).sqrt()).max(0.0);
            let ribbon = (1.0 - ((v - 0.84 + u * 0.30 + u.sin() * 0.1) * 5.0).abs())
                .max(0.0)
                .powi(2);
            let noise = ((x * 17 + y * 23) % 7) as f32 / 7.0;
            let red = (15.0 + 10.0 * glow + 4.0 * ribbon + noise) as u32;
            let green = (24.0 + 30.0 * glow + 11.0 * ribbon + noise) as u32;
            let blue = (39.0 + 39.0 * glow + 13.0 * ribbon + noise) as u32;
            image.pixel(x, y, red << 16 | green << 8 | blue, 255);
        }
    }
    image
}
