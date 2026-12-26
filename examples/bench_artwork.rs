//! Measure the same local Steam artwork path used by the cover worker, without opening the GUI.
use ruststeam::steam::artwork::{load, Kind};
use ruststeam::steam::discovery::{discover_libraries, resolve_steam_root};
use ruststeam::steam::manifest::scan_installed_games;
use std::hint::black_box;
use std::time::Instant;

fn main() {
    let root = resolve_steam_root(None).expect("installed Steam");
    let libs = discover_libraries(&root).expect("library folders");
    let games = scan_installed_games(&libs);
    for kind in [Kind::Header, Kind::Hero] {
        let run = || {
            let mut found = 0;
            let mut total_pixels = 0u64;
            for game in &games {
                if let Some(image) = load(&root, game.app_id, kind) {
                    total_pixels += u64::from(image.width()) * u64::from(image.height());
                    black_box(image);
                    found += 1;
                }
            }
            (found, total_pixels)
        };
        let expected = run();
        let mut samples = [0f64; 7];
        for t in &mut samples {
            let start = Instant::now();
            let result = run();
            *t = start.elapsed().as_secs_f64() * 1e3;
            assert_eq!(result, expected, "cache changed during measurement");
        }
        samples.sort_by(f64::total_cmp);
        println!("{kind:?}, {}/{} decoded, {} pixels: {:.2} ms median per complete set (range {:.2}..{:.2}, warm file cache, seven passes)", expected.0, games.len(), expected.1, samples[3], samples[0], samples[6]);
    }
}
