use super::*;
use std::time::Instant;

#[test]
#[ignore = "release software-renderer benchmark; run independently"]
fn dice_interaction_timing() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let (sender, events) = channel();
    platform::set_platform(Box::new(TestPlatform(window.clone(), Proxy(sender)))).unwrap();
    let app = AppWindow::new().unwrap();
    liquid::wire(&app);
    app.set_liquid_glass(true);
    app.set_card_hover_index(2);
    let profile = std::env::temp_dir().join(format!("ruststeam-dice-{}.ini", std::process::id()));
    let shared = SharedLibrary::default();
    let writer = personal::wire(&app, &shared, profile).unwrap();
    // Isolate rendering from I/O: immediately return representative-size cached artwork.
    let make_art = |w, h| {
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
        for (i, p) in pixels.make_mut_slice().iter_mut().enumerate() {
            *p = Rgb8Pixel::new((i % 223) as u8, (i % 113) as u8, (i % 251) as u8);
        }
        slint::Image::from_rgb8(pixels)
    };
    let hero = make_art(1440, 465);
    let card = make_art(460, 215);
    app.global::<Art>()
        .on_lookup(move |key| if key < 0 { hero.clone() } else { card.clone() });
    {
        let mut catalog = lock_games(&shared);
        catalog.editable = true;
        catalog.now = 700;
        for i in 1..=21 {
            catalog.games.push(InstalledGame {
                app_id: i,
                name: format!("Test game {i:02}"),
                install_dir: String::new(),
                size_on_disk: 1_000_000,
                last_played: Some(100 + u64::from(i)),
                library: "C:\\Test".into(),
                bytes_to_download: 0,
                state_flags: 4,
                last_updated: 0,
            });
        }
    }
    app.set_editable(true);
    app.set_settings_busy(false);
    app.set_library_hint(Default::default());
    app.invoke_rebuild();
    app.show().unwrap();
    window.set_size(PhysicalSize::new(1220, 790));
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(1220, 790);
    let mut paint = || {
        for event in events.try_iter() {
            event();
        }
        platform::update_timers_and_animations();
        window.draw_if_needed(|r| {
            r.render(buffer.make_mut_slice(), 1220);
        })
    };
    paint();
    let mut opened = Vec::new();
    let mut moved = Vec::new();
    let mut idle_redraws = 0;
    for _ in 0..9 {
        let at = Instant::now();
        click(&window, 1128., 40.);
        assert!(
            app.get_details_open(),
            "dice hit test must open the selected game"
        );
        assert!((1..=21).contains(&app.get_selected_game().app_id));
        paint();
        opened.push(at.elapsed().as_secs_f64() * 1000.);
        for (x, y) in [(427., 307.), (550., 305.), (580., 496.), (762., 577.)] {
            let at = Instant::now();
            window.dispatch_event(WindowEvent::PointerMoved {
                position: LogicalPosition::new(x, y),
            });
            paint();
            moved.push(at.elapsed().as_secs_f64() * 1000.);
        }
        // Pump the event loop while the panel, hover and delayed tooltip
        // settle. A single sleep skips the first render of newly visible items.
        for _ in 0..55 {
            std::thread::sleep(Duration::from_millis(16));
            paint();
        }
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(16));
            if paint() {
                idle_redraws += 1;
            }
        }
        key(&window, Key::Escape);
        assert!(!app.get_details_open());
        paint();
        std::thread::sleep(Duration::from_millis(340));
        paint();
    }
    assert!(idle_redraws <= 3, "idle dice frames: {idle_redraws}");
    opened.sort_by(f64::total_cmp);
    moved.sort_by(f64::total_cmp);
    println!("dice: click + first paint median {:.2} ms, range {:.2}..{:.2}; hover median {:.2} ms, p90 {:.2}; idle redraws {idle_redraws}/27", opened[4],opened[0],opened[8],moved[moved.len()/2],moved[moved.len()*9/10]);
    app.hide().unwrap();
    writer.finish();
}

/// Costs of sustained input, including redraws between wheel events.
#[test]
#[ignore = "timing benchmark"]
fn details_continuous_timing() {
    let (sender, events) = channel();
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    platform::set_platform(Box::new(TestPlatform(window.clone(), Proxy(sender)))).unwrap();
    let app = AppWindow::new().unwrap();
    liquid::wire(&app);
    app.set_liquid_glass(true);
    app.set_card_hover_index(2);
    let shared = SharedLibrary::default();
    let profile =
        std::env::temp_dir().join(format!("ruststeam-details-{}.txt", std::process::id()));
    let writer = personal::wire(&app, &shared, profile).unwrap();
    let art = |w, h| {
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
        for (i, p) in pixels.make_mut_slice().iter_mut().enumerate() {
            *p = Rgb8Pixel::new((i % 223) as u8, (i % 113) as u8, (i % 251) as u8);
        }
        slint::Image::from_rgb8(pixels)
    };
    let hero = art(1440, 465);
    let card = art(460, 215);
    app.global::<Art>()
        .on_lookup(move |key| if key < 0 { hero.clone() } else { card.clone() });
    {
        let mut catalog = lock_games(&shared);
        catalog.editable = true;
        catalog.now = 700;
        for i in 1..=21 {
            catalog.games.push(InstalledGame {
                app_id: i,
                name: format!("Test game {i:02}"),
                install_dir: String::new(),
                size_on_disk: 1_000_000,
                last_played: Some(100 + u64::from(i)),
                library: "C:\\Test".into(),
                bytes_to_download: 0,
                state_flags: 4,
                last_updated: 0,
            });
        }
        for i in 1..=6 {
            catalog
                .profile
                .collections
                .insert(format!("Collection {i}"), Default::default());
        }
    }
    app.set_editable(true);
    app.set_settings_busy(false);
    app.set_library_hint(Default::default());
    app.invoke_rebuild();
    app.show().unwrap();
    window.set_size(PhysicalSize::new(1220, 790));
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(1220, 790);
    let mut frame = || {
        for event in events.try_iter() {
            event()
        }
        platform::update_timers_and_animations();
        window.draw_if_needed(|renderer| {
            renderer.render(buffer.make_mut_slice(), 1220);
        })
    };
    frame();
    // Same cadence in both states. Compare actual rendered frame costs and
    // count a frame only when the framework requests repainting.
    for open in [false, true] {
        if open {
            click(&window, 1128., 40.);
            assert!(app.get_details_open());
        }
        for _ in 0..50 {
            frame();
            std::thread::sleep(Duration::from_millis(10));
        }
        for phase in ["idle", "hover", "scroll"] {
            let time = Instant::now();
            let mut frames = Vec::new();
            for tick in 0..120 {
                let deadline = Instant::now() + Duration::from_millis(16);
                let start = Instant::now();
                match phase {
                    "hover" => {
                        let positions = if open {
                            [
                                (450., 305.),
                                (530., 305.),
                                (590., 305.),
                                (650., 305.),
                                (700., 305.),
                                (700., 330.),
                            ]
                        } else {
                            [
                                (350., 400.),
                                (540., 400.),
                                (730., 400.),
                                (900., 400.),
                                (1000., 400.),
                                (1000., 440.),
                            ]
                        };
                        let (x, y) = positions[tick / 4 % positions.len()];
                        window.dispatch_event(WindowEvent::PointerMoved {
                            position: LogicalPosition::new(x, y),
                        });
                    }
                    "scroll" => {
                        let (x, y) = if open { (880., 620.) } else { (890., 610.) };
                        if tick % 2 == 0 {
                            window.dispatch_event(WindowEvent::PointerScrolled {
                                position: LogicalPosition::new(x, y),
                                delta_x: 0.,
                                delta_y: if tick % 40 < 20 { -48. } else { 48. },
                            });
                        }
                    }
                    _ => {}
                }
                if frame() {
                    frames.push(start.elapsed().as_secs_f64() * 1000.);
                }
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            }
            let wall = time.elapsed().as_secs_f64();
            frames.sort_by(f64::total_cmp);
            let p90 = frames
                .get(frames.len() * 9 / 10)
                .copied()
                .unwrap_or_default();
            let late = frames.iter().filter(|&&ms| ms > 16.667).count();
            println!("open={open} phase={phase} frames={}/120 p90={p90:.2}ms late={late} total-render={:.1}ms wall={wall:.2}s",frames.len(),frames.iter().sum::<f64>());
            if phase == "idle" {
                assert!(
                    frames.len() <= 3,
                    "modal is continuously redrawing while idle"
                );
            }
        }
        assert_eq!(app.get_details_open(), open);
    }
    key(&window, Key::Escape);
    assert!(!app.get_details_open());
    app.hide().unwrap();
    writer.finish();
}
