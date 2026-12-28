//! Read-only access to the artwork already cached by the local Steam client.

use std::cmp::Reverse;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use image::{ImageReader, Limits, RgbImage};

const HEADERS: &[&str] = &[
    "library_header_russian",
    "header_russian",
    "library_header",
    "header",
];
const HEROES: &[&str] = &["library_hero_russian", "library_hero"];
const CAPSULES: &[&str] = &[
    "library_capsule_russian",
    "library_600x900_russian",
    "library_capsule",
    "library_600x900",
];

/// Prefer artwork matching the destination aspect ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Header,
    Hero,
}

impl Kind {
    fn names(self) -> impl Iterator<Item = &'static str> {
        let (first, second) = match self {
            Self::Header => (HEADERS, HEROES),
            Self::Hero => (HEROES, HEADERS),
        };
        first.iter().chain(second).chain(CAPSULES).copied()
    }

    fn bounds(self) -> (u32, u32) {
        match self {
            Self::Header => (460, 215),
            Self::Hero => (1440, 540),
        }
    }
}

/// Load a bounded RGB thumbnail, keeping the original aspect ratio. Call on
/// a worker thread. Cache misses and damaged files are normal during updates.
pub fn load(steam_root: &Path, app_id: u32, kind: Kind) -> Option<RgbImage> {
    load_matching(steam_root, app_id, kind, |_| true)
}

/// A blank Steam hero is intended for a separate logo. Try the next local
/// header/capsule rather than forcing the generic illustration.
pub fn load_illustrated(steam_root: &Path, app_id: u32, kind: Kind) -> Option<RgbImage> {
    load_matching(steam_root, app_id, kind, |pixels| {
        kind != Kind::Hero || has_detail(pixels)
    })
}

pub fn has_detail(pixels: &RgbImage) -> bool {
    let Some(first) = pixels.pixels().next() else {
        return false;
    };
    pixels.pixels().step_by(97).any(|pixel| {
        pixel
            .0
            .into_iter()
            .zip(first.0)
            .any(|(a, b)| a.abs_diff(b) > 18)
    })
}

fn load_matching(
    steam_root: &Path,
    app_id: u32,
    kind: Kind,
    accept: impl Fn(&RgbImage) -> bool,
) -> Option<RgbImage> {
    let cache = steam_root.join("appcache/librarycache");
    if app_id == 0 || !cache.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    collect(&cache.join(app_id.to_string()), kind, true, &mut files);
    // Steam can leave multiple revisions of the same image in hash folders.
    files.sort_unstable();
    for (_, _, path) in files {
        if let Some(image) = decode(&path, kind).filter(&accept) {
            return Some(image);
        }
    }
    // Older clients keep every app's images in one directory. Probe only
    // this app's names instead of listing the whole cache for every card.
    kind.names().find_map(|name| {
        ["jpg", "png"].into_iter().find_map(|ext| {
            decode(&cache.join(format!("{app_id}_{name}.{ext}")), kind).filter(&accept)
        })
    })
}

/// Optional per-user overrides live entirely outside Steam's cache. Names
/// consist of the numeric app id and an optional suffix for a wide banner.
pub fn custom(folder: &Path, app_id: u32, kind: Kind) -> Option<RgbImage> {
    if app_id == 0 {
        return None;
    }
    let suffix = if kind == Kind::Hero { "_hero" } else { "" };
    ["png", "jpg", "jpeg"]
        .into_iter()
        .find_map(|ext| decode(&folder.join(format!("{app_id}{suffix}.{ext}")), kind))
}

type Candidate = (usize, Reverse<Option<SystemTime>>, PathBuf);

/// Visit the app directory and at most one layer of asset hash folders.
/// Skip symlinks, hashed icons, logos and intentionally blurred backgrounds.
fn collect(dir: &Path, kind: Kind, descend: bool, files: &mut Vec<Candidate>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.take(64).flatten() {
        let Ok(ty) = entry.file_type() else { continue };
        if descend && ty.is_dir() {
            collect(&entry.path(), kind, false, files);
        } else if ty.is_file() {
            let path = entry.path();
            let Some(stem) = path.file_stem() else {
                continue;
            };
            if let Some(rank) = kind
                .names()
                .position(|name| stem.eq_ignore_ascii_case(name))
            {
                let modified = entry.metadata().and_then(|m| m.modified()).ok();
                files.push((rank, Reverse(modified), path));
            }
        }
    }
}

fn read_image(path: &Path) -> Option<image::DynamicImage> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

fn decode(path: &Path, kind: Kind) -> Option<RgbImage> {
    let image = read_image(path)?;
    let (width, height) = kind.bounds();
    if image.width() > width || image.height() > height {
        if let Some(result) = image
            .as_rgb8()
            .and_then(|rgb| shrink_small_rgb(rgb, width, height))
        {
            return Some(result);
        }
        Some(image.thumbnail(width, height).into_rgb8())
    } else {
        Some(image.into_rgb8())
    }
}

// Only explicitly selected local image files are accepted, never network paths.
fn local_file(value: &str) -> Option<&Path> {
    let path = Path::new(value);
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !path.is_absolute() || !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        return None;
    }
    #[cfg(windows)]
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
    {
        return None;
    }
    Some(path)
}

/// Decode with the same limits used by the renderer, on the profile worker.
pub fn valid_image(value: &str) -> bool {
    local_file(value).and_then(read_image).is_some()
}

pub fn wallpaper(value: &str) -> Option<RgbImage> {
    let image = read_image(local_file(value)?)?;
    Some(if image.width() > 1920 || image.height() > 1080 {
        image.thumbnail(1920, 1080).into_rgb8()
    } else {
        image.into_rgb8()
    })
}

pub fn brand_icon(value: &str) -> Option<image::RgbaImage> {
    let image = read_image(local_file(value)?)?;
    Some(image.thumbnail(96, 96).into_rgba8())
}

/// Compose only requested visible images on the decoder thread.
pub fn decorate(
    design: &crate::profile::Design,
    kind: Kind,
    fallback: impl FnOnce() -> Option<RgbImage>,
) -> (Option<RgbImage>, bool) {
    let (base, mark) = match kind {
        Kind::Header => (&design.cover, &design.avatar),
        Kind::Hero => (&design.banner, &design.logo),
    };
    let selected = local_file(base).and_then(|p| decode(p, kind));
    let invalid = !base.is_empty() && selected.is_none();
    let pixels = selected.or_else(fallback);
    if mark.is_empty() {
        return (pixels, invalid);
    }
    let Some(overlay) = local_file(mark).and_then(read_image) else {
        return (pixels, true);
    };
    let (w, h) = kind.bounds();
    let mut pixels = pixels.unwrap_or_else(|| RgbImage::from_pixel(w, h, image::Rgb([26, 30, 44])));
    let (w, h) = pixels.dimensions();
    // Slint center-crops the base. Anchor the mark inside the visible
    // landscape region even when the source is a square or a portrait.
    let (visible_w, visible_h) = match kind {
        Kind::Header => (w.min(h * 2), h.min(w * 2 / 5)),
        Kind::Hero => (w.min(h * 3), h.min(w / 4)),
    };
    let pad = visible_w.min(visible_h) / 16;
    let max_width = if kind == Kind::Hero {
        visible_w / 3
    } else {
        visible_h / 3
    };
    let overlay = overlay
        .thumbnail(max_width.max(1).min(w), (visible_h / 3).max(1))
        .into_rgba8();
    let left = if kind == Kind::Hero {
        (w - overlay.width()) / 2
    } else {
        (w - visible_w) / 2 + pad
    };
    let top = if kind == Kind::Hero {
        (h - overlay.height()) / 2
    } else {
        ((h + visible_h) / 2).saturating_sub(overlay.height() + pad)
    };
    for (x, y, src) in overlay.enumerate_pixels() {
        if let Some(dst) = pixels.get_pixel_mut_checked(left + x, top + y) {
            let alpha = u32::from(src[3]);
            for c in 0..3 {
                dst[c] = ((u32::from(src[c]) * alpha + u32::from(dst[c]) * (255 - alpha) + 127)
                    / 255) as u8;
            }
        }
    }
    (Some(pixels), invalid)
}

/// Fast path for a modest RGB downscale (typical Steam heroes are 1920x620).
/// Keep the same sampling cells and rounded box averages as image::thumbnail.
/// Other formats and larger reductions stay on the generic implementation.
fn shrink_small_rgb(input: &RgbImage, max_width: u32, max_height: u32) -> Option<RgbImage> {
    let (width, height) = input.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let ratio =
        (f64::from(max_width) / f64::from(width)).min(f64::from(max_height) / f64::from(height));
    if !(0.5..1.0).contains(&ratio) {
        return None;
    }
    let w = (f64::from(width) * ratio).round().max(1.0) as u32;
    let h = (f64::from(height) * ratio).round().max(1.0) as u32;
    // At most two samples per axis. The library uses f32 bounds even for RGB8.
    let cells = |src: u32, dst: u32| {
        let scale = src as f32 / dst as f32;
        (0..dst).map(move |i| {
            let at = i as f32 * scale;
            let first = (at.ceil() as usize).min(src as usize - 1);
            let end = ((at + scale).ceil() as usize).min(src as usize);
            (first, end - 1)
        })
    };
    let columns: Vec<_> = cells(width, w).map(|(a, b)| (3 * a, 3 * b)).collect();
    let stride = width as usize * 3;
    let data = input.as_raw();
    let mut out = RgbImage::new(w, h);
    out.set_color_space(input.color_space()).ok()?;
    for ((y0, y1), row) in cells(height, h).zip(out.as_mut().chunks_exact_mut(w as usize * 3)) {
        let top = &data[y0 * stride..(y0 + 1) * stride];
        let bottom = &data[y1 * stride..(y1 + 1) * stride];
        for (&(a, b), pixel) in columns.iter().zip(row.as_chunks_mut::<3>().0) {
            for c in 0..3 {
                // A 1-wide/high cell simply repeats a sample: the rounded
                // four-way mean is identical in the 1-, 2- and 4-sample cases.
                pixel[c] = ((u16::from(top[a + c])
                    + u16::from(top[b + c])
                    + u16::from(bottom[a + c])
                    + u16::from(bottom[b + c])
                    + 2)
                    / 4) as u8;
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::{load, Kind};
    use image::RgbImage;
    use std::{fs, path::PathBuf};

    struct Cache(PathBuf);

    impl Cache {
        fn new(case: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("ruststeam-artwork-{}-{case}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn path(&self, name: &str) -> PathBuf {
            let path = self.0.join("appcache/librarycache").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            path
        }

        fn put(&self, name: &str, width: u32, height: u32) {
            RgbImage::new(width, height).save(self.path(name)).unwrap();
        }
    }

    impl Drop for Cache {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn bland_hero_does_not_hide_a_detailed_local_header() {
        let cache = Cache::new("illustration");
        cache.put("440/aa/library_hero.jpg", 90, 30);
        let mut header = RgbImage::new(42, 20);
        for x in 0..21 {
            for y in 0..20 {
                header.put_pixel(x, y, image::Rgb([230, 90, 15]));
            }
        }
        header
            .save(cache.path("440/bb/library_header.png"))
            .unwrap();
        let image = super::load_illustrated(&cache.0, 440, Kind::Hero).unwrap();
        assert_eq!(image.dimensions(), (42, 20));
        assert_eq!(image.get_pixel(0, 0).0, [230, 90, 15]);
        assert!(super::load_illustrated(&cache.0, 999, Kind::Hero).is_none());
    }

    #[test]
    fn prefers_localized_headers_and_distinct_hero_in_hash_folders() {
        let cache = Cache::new("hash");
        cache.put("440/header.jpg", 20, 10);
        cache.put("440/11ab/library_header_russian.jpg", 24, 12);
        cache.put("440/ab22/library_hero.jpg", 60, 20);
        assert_eq!(
            load(&cache.0, 440, Kind::Header).unwrap().dimensions(),
            (24, 12)
        );
        assert_eq!(
            load(&cache.0, 440, Kind::Hero).unwrap().dimensions(),
            (60, 20)
        );
    }

    #[test]
    fn supports_legacy_names_and_scales_to_fit_without_stretching() {
        let cache = Cache::new("flat");
        cache.put("440_header.png", 920, 430);
        cache.put("440_library_hero.jpg", 1600, 400);
        assert_eq!(
            load(&cache.0, 440, Kind::Header).unwrap().dimensions(),
            (460, 215)
        );
        assert_eq!(
            load(&cache.0, 440, Kind::Hero).unwrap().dimensions(),
            (1440, 360)
        );
    }

    #[test]
    fn falls_back_after_damaged_or_excessive_files() {
        let cache = Cache::new("corrupt");
        fs::write(cache.path("440/header.jpg"), b"broken").unwrap();
        cache.put("440/library_hero.png", 4097, 1);
        cache.put("440/library_600x900.jpg", 60, 90);
        for kind in [Kind::Header, Kind::Hero] {
            assert_eq!(load(&cache.0, 440, kind).unwrap().dimensions(), (60, 90));
        }
    }

    #[test]
    fn overlays_preserve_alpha_and_missing_custom_files_keep_fallback() {
        let cache = Cache::new("overlay");
        let logo = cache.path("logo.png");
        image::RgbaImage::from_pixel(12, 12, image::Rgba([200, 0, 0, 128]))
            .save(&logo)
            .unwrap();
        let design = crate::profile::Design {
            logo: logo.to_string_lossy().into_owned(),
            cover: "missing".into(),
            ..Default::default()
        };
        let fallback = || Some(RgbImage::new(90, 45));
        let (hero, bad) = super::decorate(&design, Kind::Hero, fallback);
        assert!(!bad);
        let hero = hero.unwrap();
        assert_eq!(hero.get_pixel(45, 22)[0], 100);
        assert_eq!(hero.get_pixel(0, 0)[0], 0);
        let square = crate::profile::Design {
            avatar: design.logo.clone(),
            ..Default::default()
        };
        let (cover, bad) = super::decorate(&square, Kind::Header, || Some(RgbImage::new(200, 200)));
        assert!(!bad);
        let cover = cover.unwrap();
        let marked: Vec<_> = cover
            .enumerate_pixels()
            .filter(|(_, _, p)| p[0] > 0)
            .collect();
        assert!(!marked.is_empty());
        assert!(marked.iter().all(|(_, y, _)| (60..140).contains(y)));
        assert_eq!(
            super::decorate(&design, Kind::Header, fallback),
            (fallback(), true)
        );
        assert!(super::wallpaper(r"\\server\folder\image.jpg").is_none());
    }

    #[test]
    fn separate_custom_art_and_banner_ignore_bad_or_unrelated_files() {
        let cache = Cache::new("custom");
        fs::create_dir_all(&cache.0).unwrap();
        fs::write(cache.0.join("9.png"), b"broken").unwrap();
        RgbImage::new(32, 16).save(cache.0.join("9.jpg")).unwrap();
        RgbImage::new(96, 24)
            .save(cache.0.join("9_hero.png"))
            .unwrap();
        assert_eq!(
            super::custom(&cache.0, 9, Kind::Header)
                .unwrap()
                .dimensions(),
            (32, 16)
        );
        assert_eq!(
            super::custom(&cache.0, 9, Kind::Hero).unwrap().dimensions(),
            (96, 24)
        );
        assert!(super::custom(&cache.0, 90, Kind::Hero).is_none());
    }

    #[test]
    fn small_rgb_shrink_matches_reference_pixels_and_dimensions() {
        for (w, h, limit_w, limit_h) in [
            (1920, 620, 1440, 540),
            (920, 430, 460, 215),
            (15, 11, 12, 8),
            (17, 3, 10, 4),
            (1, 21, 10, 14),
            (4, 17, 4, 11),
        ] {
            let pic = RgbImage::from_fn(w, h, |x, y| {
                image::Rgb([
                    (x * 37 + y * 139) as u8,
                    (x ^ (y * 17)) as u8,
                    (x * y) as u8,
                ])
            });
            let fast = super::shrink_small_rgb(&pic, limit_w, limit_h).unwrap();
            let reference = image::DynamicImage::ImageRgb8(pic)
                .thumbnail(limit_w, limit_h)
                .into_rgb8();
            assert_eq!(fast.dimensions(), reference.dimensions());
            assert_eq!(fast.color_space(), reference.color_space());
            assert!(
                fast.as_raw() == reference.as_raw(),
                "pixel mismatch for {w}x{h}"
            );
        }
        assert!(super::shrink_small_rgb(&RgbImage::new(0, 8), 3, 5).is_none());
        assert!(super::shrink_small_rgb(&RgbImage::new(8, 8), 3, 3).is_none());
    }

    #[test]
    fn ignores_blurred_artwork_logos_and_other_app_ids() {
        let cache = Cache::new("missing");
        assert!(load(&cache.0, 440, Kind::Hero).is_none());
        cache.put("440/library_hero_blur.jpg", 16, 5);
        cache.put("440/logo.png", 12, 12);
        cache.put("4400/header.jpg", 20, 10);
        cache.put("4400_library_hero.jpg", 20, 10);
        assert!(load(&cache.0, 440, Kind::Header).is_none());
        assert!(load(&cache.0, 440, Kind::Hero).is_none());
    }
}
