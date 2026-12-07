//! The background picture for the screen locker: the wallpaper, blurred and dimmed.
//!
//! A plain dark colour made the locked screen look like a failed resume, so the
//! locker shows a softened copy of the desktop instead.

use crate::{image::Rgba, paint};
use std::{
    env,
    fs::{self, File},
    io::{self, BufWriter},
    path::{Path, PathBuf},
};

/// Wide enough for a smooth blur, small enough to render in a moment.
const WIDTH: u32 = 1280;
/// The theme's base colour the picture is tinted towards.
const TINT: [f32; 3] = [16.0, 25.0, 39.0];
/// How much of the original picture survives the dimming.
const KEEP: f32 = 0.55;

/// Where the rendered picture is kept: `$XDG_CACHE_HOME/kawarawm/lock.png`.
pub fn path() -> Option<PathBuf> {
    env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".cache"))
        })
        .map(|cache| cache.join("kawarawm").join("lock.png"))
}

/// Writes the built-in hyprlock config. The locker runs in the wallpaper cache directory
/// when an image is available, so the config never has to interpolate a filesystem path.
pub fn hyprlock_config(has_background: bool) -> io::Result<PathBuf> {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|dir| dir.join("kawarawm"))
        .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set to an absolute path"))?;
    fs::create_dir_all(&dir)?;
    let (name, image) = if has_background {
        ("hyprlock.conf", "lock.png")
    } else {
        ("hyprlock-solid.conf", "")
    };
    let config = format!(
        "general {{
    immediate_render = true
    ignore_empty_input = true
}}

background {{
    path = {image}
    color = rgb(101927)
}}

input-field {{
    size = 240, 48
    fade_on_empty = false
    capslock_color = rgb(e8ad55)
}}

label {{
    text = $LAYOUT
    color = rgb(e8edf4)
    font_size = 13
    position = 0, -48
    halign = center
    valign = center
}}
"
    );
    let path = dir.join(name);
    let temporary = path.with_extension(format!("conf.{}.tmp", std::process::id()));
    fs::write(&temporary, config)?;
    fs::rename(temporary, &path)?;
    Ok(path)
}

/// Blurs and dims `wallpaper`, or blurs the built-in background, which is dark already.
pub fn render(wallpaper: Option<&Rgba>) -> Rgba {
    let (source, keep) = match wallpaper {
        Some(image) => (flatten(image), KEEP),
        None => (from_canvas(&paint::background(false)), 1.0),
    };
    let height = (u64::from(WIDTH) * u64::from(source.height) / u64::from(source.width.max(1)))
        .clamp(1, u64::from(WIDTH) * 4) as u32;
    let mut image = source.resize(WIDTH, height);
    let radius = (WIDTH / 80) as usize;
    for _ in 0..3 {
        blur(&mut image, radius);
    }
    for pixel in image.pixels.as_chunks_mut::<4>().0 {
        for (channel, tint) in pixel.iter_mut().zip(TINT) {
            *channel = (f32::from(*channel) * keep + tint * (1.0 - keep)).round() as u8;
        }
        pixel[3] = 255;
    }
    image
}

/// Writes `image` as an opaque PNG, replacing the previous file in one step.
pub fn save(image: &Rgba, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let partial = path.with_extension("png.part");
    let write = || -> io::Result<()> {
        let mut encoder = png::Encoder::new(
            BufWriter::new(File::create(&partial)?),
            image.width,
            image.height,
        );
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        // Written on every wallpaper change right before locking: speed matters more than size.
        encoder.set_compression(png::Compression::Fast);
        let rgb: Vec<u8> = image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let mut writer = encoder.write_header().map_err(io::Error::other)?;
        writer.write_image_data(&rgb).map_err(io::Error::other)?;
        writer.finish().map_err(io::Error::other)
    };
    if let Err(error) = write() {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    fs::rename(&partial, path)
}

/// Composites transparent wallpapers over the theme colour, as the desktop shows them.
fn flatten(image: &Rgba) -> Rgba {
    if image.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255) {
        return image.clone();
    }
    from_canvas(&paint::Canvas::from_rgba(image, 0x101927))
}

fn from_canvas(canvas: &paint::Canvas) -> Rgba {
    let pixels = canvas
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let argb = u32::from_ne_bytes(*p);
            [(argb >> 16) as u8, (argb >> 8) as u8, argb as u8, 255]
        })
        .collect();
    Rgba {
        width: canvas.width as u32,
        height: canvas.height as u32,
        pixels,
    }
}

/// One horizontal and one vertical box blur pass; three passes approximate a Gaussian.
fn blur(image: &mut Rgba, radius: usize) {
    let (width, height) = (image.width as usize, image.height as usize);
    let mut line = Vec::new();
    for y in 0..height {
        line.clear();
        line.extend((0..width).map(|x| (y * width + x) * 4));
        box_line(&mut image.pixels, &line, radius);
    }
    for x in 0..width {
        line.clear();
        line.extend((0..height).map(|y| (y * width + x) * 4));
        box_line(&mut image.pixels, &line, radius);
    }
}

/// Averages each pixel of `line` (pixel offsets) with `radius` neighbours on each side,
/// repeating the edge pixels beyond the ends.
fn box_line(pixels: &mut [u8], line: &[usize], radius: usize) {
    let Some(last) = line.len().checked_sub(1) else {
        return;
    };
    let source: Vec<[u32; 3]> = line
        .iter()
        .map(|&i| [0, 1, 2].map(|c| u32::from(pixels[i + c])))
        .collect();
    let at = |index: isize| source[index.clamp(0, last as isize) as usize];
    let window = 2 * radius as u32 + 1;
    let mut sum = [0u32; 3];
    for offset in -(radius as isize)..=radius as isize {
        let pixel = at(offset);
        for c in 0..3 {
            sum[c] += pixel[c];
        }
    }
    for (position, &i) in line.iter().enumerate() {
        for c in 0..3 {
            pixels[i + c] = ((sum[c] + window / 2) / window) as u8;
        }
        let leaving = at(position as isize - radius as isize);
        let entering = at(position as isize + radius as isize + 1);
        for c in 0..3 {
            sum[c] = sum[c] + entering[c] - leaving[c];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_flat_colour_and_softens_edges() {
        let mut flat = Rgba {
            width: 5,
            height: 3,
            pixels: [90, 120, 150, 255].repeat(15),
        };
        blur(&mut flat, 2);
        assert_eq!(flat.pixels, [90, 120, 150, 255].repeat(15));

        let mut edge = Rgba {
            width: 4,
            height: 1,
            pixels: [[0, 0, 0, 255], [0, 0, 0, 255], [255; 4], [255; 4]].concat(),
        };
        blur(&mut edge, 1);
        let reds: Vec<u8> = edge.pixels.iter().step_by(4).copied().collect();
        assert!(reds.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(reds[1] > 0 && reds[2] < 255);
    }

    #[test]
    fn renders_dimmed_opaque_picture_and_saves_it() {
        let white = Rgba {
            width: 16,
            height: 9,
            pixels: [255; 4].repeat(16 * 9),
        };
        let image = render(Some(&white));
        assert_eq!((image.width, image.height), (WIDTH, WIDTH * 9 / 16));
        let expected = TINT.map(|tint| (255.0 * KEEP + tint * (1.0 - KEEP)).round() as u8);
        assert_eq!(
            &image.pixels[..4],
            &[expected[0], expected[1], expected[2], 255]
        );

        let fallback = render(None);
        assert!(fallback
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[3] == 255));

        let dir = env::temp_dir().join(format!("kawarawm-lock-{}", std::process::id()));
        let path = dir.join("lock.png");
        save(&image, &path).unwrap();
        let loaded = crate::image::load(&path).unwrap();
        assert_eq!(loaded, image);
        fs::remove_dir_all(&dir).unwrap();
    }
}
