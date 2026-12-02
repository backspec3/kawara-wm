//! Icon theme lookup for the launcher and the tray (PNG and SVG).

use crate::image::Rgba;
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    sync::{OnceLock, RwLock},
};

/// Themes searched in order; hicolor is where applications install their icons.
const THEMES: [&str; 6] = [
    "hicolor",
    "Adwaita",
    "breeze",
    "Papirus",
    "elementary",
    "gnome",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    path: PathBuf,
    /// Nominal pixel size; 0 for scalable icons.
    size: u32,
    theme: usize,
}

struct Index {
    by_name: HashMap<String, Vec<Candidate>>,
}

pub fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
    {
        dirs.push(home);
    }
    let system = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(
        system
            .split(':')
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute()),
    );
    // Flatpak exports, in case the session did not add them to XDG_DATA_DIRS.
    if let Some(home) = env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/flatpak/exports/share"));
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|dir| seen.insert(dir.clone()));
    dirs
}

/// Parses an icon theme directory name such as `48x48`, `48x48@2` or `scalable`.
fn directory_size(name: &str) -> Option<u32> {
    if name == "scalable" {
        return Some(0);
    }
    let (size, scale) = name.split_once('@').unwrap_or((name, "1"));
    let (width, _) = size.split_once('x')?;
    Some(width.parse::<u32>().ok()? * scale.parse::<u32>().ok()?.max(1))
}

fn add(index: &mut Index, path: PathBuf, size: u32, theme: usize) {
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return;
    };
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    if !matches!(extension, "png" | "svg") || stem.ends_with("-symbolic") {
        return;
    }
    index
        .by_name
        .entry(stem.to_owned())
        .or_default()
        .push(Candidate { path, size, theme });
}

fn build() -> Index {
    let mut index = Index {
        by_name: HashMap::new(),
    };
    for dir in data_dirs() {
        for (rank, theme) in THEMES.iter().enumerate() {
            let Ok(sizes) = fs::read_dir(dir.join("icons").join(theme)) else {
                continue;
            };
            for size_dir in sizes.flatten() {
                let Some(size) = size_dir.file_name().to_str().and_then(directory_size) else {
                    continue;
                };
                let Ok(categories) = fs::read_dir(size_dir.path()) else {
                    continue;
                };
                for category in categories.flatten() {
                    let Ok(files) = fs::read_dir(category.path()) else {
                        continue;
                    };
                    for file in files.flatten() {
                        add(&mut index, file.path(), size, rank);
                    }
                }
            }
        }
        if let Ok(files) = fs::read_dir(dir.join("pixmaps")) {
            for file in files.flatten() {
                add(&mut index, file.path(), 64, THEMES.len());
            }
        }
    }
    index
}

static INDEX: OnceLock<RwLock<Index>> = OnceLock::new();

pub fn refresh() {
    if let Some(index) = INDEX.get() {
        let updated = build();
        *index.write().unwrap() = updated;
    }
}

/// Orders candidates: earlier theme, then the smallest PNG at least `pixels` big, then a
/// scalable SVG, then the largest smaller PNG.
fn best(candidates: &[Candidate], pixels: u32) -> Option<&Candidate> {
    candidates.iter().min_by_key(|candidate| {
        let fit = match candidate.size {
            0 => (1, 0),
            size if size >= pixels => (0, size - pixels),
            size => (2, pixels - size),
        };
        (candidate.theme, fit)
    })
}

fn render_svg(path: &Path, pixels: u32) -> Result<Rgba, String> {
    let data = fs::read(path).map_err(|error| error.to_string())?;
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default())
        .map_err(|error| error.to_string())?;
    let size = tree.size();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixels, pixels).ok_or("empty icon")?;
    let scale = pixels as f32 / size.width().max(size.height()).max(1.0);
    let offset_x = (pixels as f32 - size.width() * scale) / 2.0;
    let offset_y = (pixels as f32 - size.height() * scale) / 2.0;
    let transform =
        resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, offset_x, offset_y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    // tiny-skia stores premultiplied RGBA.
    let pixels_out = pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, a]| {
            let straight = |c: u8| {
                if a == 0 {
                    0
                } else {
                    ((u16::from(c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8
                }
            };
            [straight(r), straight(g), straight(b), a]
        })
        .collect();
    Ok(Rgba {
        width: pixels,
        height: pixels,
        pixels: pixels_out,
    })
}

/// Loads a PNG, JPEG or SVG file at `pixels`×`pixels`.
pub fn load(path: &Path, pixels: u32) -> Result<Rgba, String> {
    if path.extension().is_some_and(|ext| ext == "svg") {
        return render_svg(path, pixels);
    }
    Ok(crate::image::load(path)?.resize(pixels, pixels))
}

/// Finds an icon by name (or absolute path) and renders it at `pixels`×`pixels`.
pub fn find(name: &str, theme_path: Option<&str>, pixels: u32) -> Option<Rgba> {
    let path = Path::new(name);
    if path.is_absolute() {
        return load(path, pixels).ok();
    }
    let name = name
        .strip_suffix(".png")
        .or_else(|| name.strip_suffix(".svg"))
        .unwrap_or(name);
    if let Some(dir) = theme_path.filter(|dir| !dir.is_empty()) {
        for extension in ["png", "svg"] {
            let candidate = Path::new(dir).join(format!("{name}.{extension}"));
            if candidate.is_file() {
                if let Ok(icon) = load(&candidate, pixels) {
                    return Some(icon);
                }
            }
        }
    }
    let index = INDEX.get_or_init(|| RwLock::new(build())).read().unwrap();
    let candidates = index.by_name.get(name)?;
    let mut ordered: Vec<&Candidate> = candidates.iter().collect();
    // Try the best match first and fall back if a file cannot be decoded.
    if let Some(first) = best(candidates, pixels) {
        ordered.retain(|candidate| *candidate != first);
        ordered.insert(0, first);
    }
    ordered
        .into_iter()
        .find_map(|candidate| load(&candidate.path, pixels).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(size: u32, theme: usize) -> Candidate {
        Candidate {
            path: PathBuf::from(format!("{size}-{theme}")),
            size,
            theme,
        }
    }

    #[test]
    fn parses_theme_directories() {
        assert_eq!(directory_size("48x48"), Some(48));
        assert_eq!(directory_size("24x24@2"), Some(48));
        assert_eq!(directory_size("scalable"), Some(0));
        assert_eq!(directory_size("symbolic"), None);
    }

    #[test]
    fn prefers_a_large_enough_png_then_svg() {
        let all = [
            candidate(16, 0),
            candidate(48, 0),
            candidate(256, 0),
            candidate(0, 0),
        ];
        assert_eq!(best(&all, 40).unwrap().size, 48);
        let small = [candidate(16, 0), candidate(0, 0)];
        assert_eq!(best(&small, 40).unwrap().size, 0);
        let themed = [candidate(48, 1), candidate(16, 0)];
        assert_eq!(best(&themed, 40).unwrap().theme, 0);
    }

    #[test]
    fn renders_svg() {
        let path = env::temp_dir().join(format!("kawarawm-icon-{}.svg", std::process::id()));
        fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#ff0000"/></svg>"##,
        )
        .unwrap();
        let icon = load(&path, 8).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!((icon.width, icon.height), (8, 8));
        assert_eq!(&icon.pixels[..4], &[255, 0, 0, 255]);
    }
}
