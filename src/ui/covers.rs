//! Visible delegates request their own artwork. Decode on one worker and
//! keep only a bounded set of recent images on the event-loop thread.
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;

use ruststeam::steam::artwork::{custom, load, Kind};
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer};

use super::{AppWindow, Art};

#[derive(Default)]
struct Cache {
    root: Option<PathBuf>,
    generation: i32,
    pending: HashSet<i32>,
    // Positive keys are headers, negative keys are larger landscape images.
    images: VecDeque<(i32, Image)>,
}

impl Cache {
    fn insert(&mut self, key: i32, pixels: Image) {
        self.pending.remove(&key);
        let limit = if key < 0 { 3 } else { 48 };
        let same_kind = |(id, _): &(i32, Image)| (*id < 0) == (key < 0);
        if let Some((index, _)) = self
            .images
            .iter()
            .enumerate()
            .filter(|(_, item)| same_kind(item))
            .nth(limit - 1)
        {
            self.images.remove(index);
        }
        self.images.push_front((key, pixels));
    }

    fn lookup(&mut self, key: i32) -> Option<Image> {
        let index = self.images.iter().position(|(id, _)| *id == key)?;
        let item = self.images.remove(index)?;
        let image = item.1.clone();
        self.images.push_front(item);
        Some(image)
    }
}

// Some utilities ship a solid-color hero intended for a separate logo layer.
// Let the illustrated fallback show through those empty backgrounds.
fn has_detail(pixels: &image::RgbImage) -> bool {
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

struct Request {
    root: PathBuf,
    key: i32,
    generation: i32,
}

pub(super) fn wire(
    app: &AppWindow,
    library: &super::SharedLibrary,
) -> Result<(), slint::PlatformError> {
    let library = library.clone();
    let (send, receive) = mpsc::channel::<Request>();
    let weak = app.as_weak();
    std::thread::Builder::new()
        .name("covers".into())
        .spawn(move || {
            let folder = super::settings_file_path().with_file_name("covers");
            while let Ok(request) = receive.recv() {
                let kind = if request.key < 0 {
                    Kind::Hero
                } else {
                    Kind::Header
                };
                let id = request.key.unsigned_abs();
                let mut icon = None;
                let (pixels, invalid) = if id == 0 {
                    let (path, icon_path) = {
                        let data = super::lock_games(&library);
                        (
                            data.profile.wallpaper.clone(),
                            data.profile.brand_icon.clone(),
                        )
                    };
                    icon = ruststeam::steam::artwork::brand_icon(&icon_path).map(|img| {
                        SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                            img.as_raw(),
                            img.width(),
                            img.height(),
                        )
                    });
                    let img = ruststeam::steam::artwork::wallpaper(&path);
                    let bad = (!path.is_empty() && img.is_none())
                        || (!icon_path.is_empty() && icon.is_none());
                    (img, bad)
                } else {
                    let design = super::lock_games(&library)
                        .profile
                        .designs
                        .get(&id)
                        .cloned()
                        .unwrap_or_default();
                    ruststeam::steam::artwork::decorate(&design, kind, || {
                        custom(&folder, id, kind).or_else(|| {
                            if request.root.as_os_str().is_empty() {
                                return None;
                            }
                            load(&request.root, id, kind)
                                .filter(|p| kind != Kind::Hero || has_detail(p))
                        })
                    })
                };
                let pixels = pixels.map(|p| {
                    SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
                        p.as_raw(),
                        p.width(),
                        p.height(),
                    )
                });
                if weak
                    .upgrade_in_event_loop(move |app| {
                        if app.global::<Art>().get_generation() != request.generation {
                            return;
                        }
                        if invalid {
                            app.set_status_hint(
                                "Проверьте путь к изображению • JPG или PNG до 8 МиБ, до 4096 px."
                                    .into(),
                            );
                        }
                        let image = pixels.map(Image::from_rgb8).unwrap_or_default();
                        if request.key == 0 {
                            app.set_brand_image(icon.map(Image::from_rgba8).unwrap_or_default());
                            app.set_wallpaper_image(image);
                            return;
                        }
                        app.global::<Art>()
                            .invoke_received(request.key, request.generation, image);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;

    let art = app.global::<Art>();
    let cache = Rc::new(RefCell::new(Cache::default()));
    let state = cache.clone();
    let wallpaper = send.clone();
    let weak = app.as_weak();
    art.on_reset(move |folder, enabled| {
        let Some(app) = weak.upgrade() else { return };
        let art = app.global::<Art>();
        let generation = art.get_generation().wrapping_add(1);
        *state.borrow_mut() = Cache {
            root: enabled.then(|| PathBuf::from(folder.as_str())),
            generation,
            ..Default::default()
        };
        art.set_generation(generation);
        if app.get_wallpaper_path().is_empty() && app.get_brand_icon().is_empty() {
            app.set_brand_image(Image::default());
            app.set_wallpaper_image(Image::default());
        } else if wallpaper
            .send(Request {
                root: PathBuf::new(),
                key: 0,
                generation,
            })
            .is_err()
        {
            app.set_status_hint("Не удалось загрузить фон.".into());
        }
    });

    let state = cache.clone();
    art.on_cached(move |key| state.borrow_mut().lookup(key).unwrap_or_default());

    let state = cache.clone();
    art.on_lookup(move |key| {
        let mut state = state.borrow_mut();
        if key == 0 {
            return Image::default();
        }
        if let Some(image) = state.lookup(key) {
            return image;
        }
        if let Some(root) = state.root.clone() {
            if state.pending.insert(key)
                && send
                    .send(Request {
                        root,
                        key,
                        generation: state.generation,
                    })
                    .is_err()
            {
                state.pending.remove(&key);
            }
        }
        Image::default()
    });

    let weak = app.as_weak();
    art.on_received(move |key, generation, image| {
        if generation != cache.borrow().generation {
            return;
        }
        cache.borrow_mut().insert(key, image);
        if let Some(app) = weak.upgrade() {
            let art = app.global::<Art>();
            art.set_revision(art.get_revision().wrapping_add(1));
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solid_hero_uses_the_fallback_but_detailed_art_is_kept() {
        let mut pixels = image::RgbImage::new(220, 100);
        assert!(!has_detail(&pixels));
        pixels.put_pixel(97, 0, image::Rgb([240, 1, 7]));
        assert!(has_detail(&pixels));
    }
    #[test]
    fn headers_and_heroes_have_independent_budgets_and_hits_refresh_recency() {
        let mut cache = Cache::default();
        for key in 1..=48 {
            cache.insert(key, Image::default());
        }
        for key in -4..0 {
            cache.insert(key, Image::default());
        }
        assert!(cache.lookup(1).is_some());
        cache.insert(49, Image::default());
        assert!(cache.lookup(2).is_none());
        assert!(cache.lookup(1).is_some());
        assert!(cache.lookup(-4).is_none());
        assert_eq!(cache.images.len(), 51);
    }
}
