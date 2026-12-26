//! Repeatable CPU-only parser timing and optional read-only installed library scan.
//! cargo run --release --example bench_manifest --locked --offline -- --installed
use ruststeam::steam::discovery::discover_library_folders_with;
use ruststeam::steam::manifest::{parse_app_manifest, scan_installed_games};
use std::hint::black_box;
use std::time::Instant;

fn sample(label: &str, count: u32, mut operation: impl FnMut()) {
    for _ in 0..count.min(16) {
        operation();
    }
    let mut samples = [0f64; 9];
    for time in &mut samples {
        let start = Instant::now();
        for _ in 0..count {
            operation();
        }
        *time = start.elapsed().as_secs_f64() * 1e6 / f64::from(count);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{label}: median {:.3} us/op (min {:.3}, max {:.3}, 9 batches of {count})",
        samples[4], samples[0], samples[8]
    );
}

fn main() {
    let mut input = String::from(
        r#""AppState" { "appid" "1000" "name" "Café Мир" "installdir" "Demo" "StateFlags" "4" "SizeOnDisk" "12345000" "LastPlayed" "1727770000" "LastUpdated" "1727760000" "BytesDownloaded" "100" "BytesToDownload" "100" "InstalledDepots" {"#,
    );
    for id in 0..12 {
        input.push_str(&format!(
            r#""{id}" {{ "manifest" "123456789012345678" "size" "1024000" }}"#
        ));
    }
    input.push_str("} }");
    let expected = parse_app_manifest(&input).expect("valid synthetic fixture");
    assert_eq!(expected.app_id, 1000);
    sample("synthetic manifest", 10_000, || {
        black_box(parse_app_manifest(black_box(&input)).unwrap());
    });

    if std::env::args().skip(1).any(|arg| arg == "--installed") {
        let folders = discover_library_folders_with(None).expect("installed Steam libraries");
        let n = scan_installed_games(&folders).len();
        println!(
            "Read-only scan: {} library roots, {n} installed games",
            folders.len()
        );
        sample("warm filesystem scan", 10, || {
            assert_eq!(
                black_box(scan_installed_games(black_box(&folders))).len(),
                n
            );
        });
    }
}
