//! Exercise the live Slint component without opening Windows or calling Steam.
//! Set RUSTSTEAM_PREVIEW_DIR to also render the local library there (read-only).
use super::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{
    self, EventLoopProxy, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{EventLoopError, LogicalPosition, Model, PhysicalSize, Rgb8Pixel, SharedPixelBuffer};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

type Event = Box<dyn FnOnce() + Send>;
#[derive(Clone)]
struct Proxy(Sender<Event>);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        Ok(())
    }
    fn invoke_from_event_loop(&self, event: Event) -> Result<(), EventLoopError> {
        self.0
            .send(event)
            .map_err(|_| EventLoopError::EventLoopTerminated)
    }
}

struct TestPlatform(Rc<MinimalSoftwareWindow>, Proxy);

impl Platform for TestPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(self.1.clone()))
    }
}

fn draw(window: &MinimalSoftwareWindow) -> SharedPixelBuffer<Rgb8Pixel> {
    platform::update_timers_and_animations();
    let size = window.size();
    let mut buffer = SharedPixelBuffer::new(size.width, size.height);
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(buffer.make_mut_slice(), size.width as usize);
    });
    buffer
}

fn click(window: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    window.dispatch_event(WindowEvent::PointerReleased { position, button });
    platform::update_timers_and_animations();
}

fn key(window: &MinimalSoftwareWindow, text: impl Into<slint::SharedString>) {
    let text = text.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
    platform::update_timers_and_animations();
}

fn hover_frame(window: &MinimalSoftwareWindow, x: f32, y: f32) -> SharedPixelBuffer<Rgb8Pixel> {
    window.dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(x, y),
    });
    draw(window);
    std::thread::sleep(Duration::from_millis(235));
    draw(window)
}

fn pixel(frame: &SharedPixelBuffer<Rgb8Pixel>, x: usize, y: usize) -> [u8; 3] {
    let offset = (y * frame.width() as usize + x) * 3;
    frame.as_bytes()[offset..offset + 3].try_into().unwrap()
}

fn capture_hover(frame: &SharedPixelBuffer<Rgb8Pixel>, name: &str) {
    if let Some(dir) = std::env::var_os("RUSTSTEAM_HOVER_PREVIEW_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        image::save_buffer(
            PathBuf::from(dir).join(format!("{name}.png")),
            frame.as_bytes(),
            frame.width(),
            frame.height(),
            image::ColorType::Rgb8,
        )
        .unwrap();
    }
}

// Slint installs one process-wide event-loop proxy. Exercise hover on the
// same headless platform after the existing library regression scenario.
fn card_hover_keeps_clicks_and_neighbours_stable(window: &MinimalSoftwareWindow) {
    let app = AppWindow::new().unwrap();
    let demos = (1..=24)
        .map(|id| GameEntry {
            name: match id {
                1 => "ASTRONEER".into(),
                2 => "Metro Redux".into(),
                3 => "People Playground".into(),
                _ => format!("Demo game {id:02}").into(),
            },
            app_id: id,
            size_text: "15.2 GB".into(),
            status: GameStatus::Installed,
            initials: format!("{id:02}").into(),
            streak: if id == 1 { 14 } else { 0 },
            has_played: true,
            last_played: "22 мин назад".into(),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    app.set_game_entries(slint::ModelRc::new(slint::VecModel::from(demos.clone())));
    app.set_featured_games(slint::ModelRc::new(slint::VecModel::from(vec![
        demos[0].clone(),
        demos[1].clone(),
    ])));
    app.set_editable(true);
    app.set_settings_busy(false);
    app.set_show_hero(true);
    app.set_accent_index(2);
    app.set_palette_index(1);
    app.show().unwrap();
    window.set_size(PhysicalSize::new(1220, 790));
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    let (details, selected) = channel();
    app.on_details(move |id| details.send(id).unwrap());
    let (favorites, starred) = channel();
    let (played, launches) = channel();
    app.on_game_clicked(move |id| played.send(id).unwrap());
    app.on_edit(move |action, id, _| {
        if action == Edit::Favorite {
            favorites.send(id).unwrap();
        }
    });

    {
        let idle = hover_frame(window, 100., 50.);
        let hovered = hover_frame(window, 580., 365.);
        // Fixed inter-card gap at x=474. Enlarging the second card must
        // cover this point, but cannot move the first card's artwork.
        assert_ne!(
            pixel(&idle, 474, 365),
            pixel(&hovered, 474, 365),
            "lift did not lift"
        );
        assert_eq!(
            pixel(&idle, 350, 345),
            pixel(&hovered, 350, 345),
            "lift shifted a neighbour"
        );
        capture_hover(&hovered, "hover-lift");
        click(window, 580., 365.);
        assert_eq!(selected.try_recv().unwrap(), 2);
        // A nested favorite control keeps the ancestor's hover active;
        // clicking it must not also open the card underneath.
        click(window, 690., 325.);
        assert_eq!(starred.try_recv().unwrap(), 2);
        assert!(selected.try_recv().is_err());
        let nested = hover_frame(window, 690., 325.);
        assert_ne!(
            pixel(&idle, 474, 365),
            pixel(&nested, 474, 365),
            "nested action lost hover"
        );
        click(window, 688., 448.);
        assert_eq!(launches.try_recv().unwrap(), 2);
        assert!(selected.try_recv().is_err());
        let left = hover_frame(window, 100., 50.);
        assert_eq!(
            pixel(&idle, 474, 365),
            pixel(&left, 474, 365),
            "lift did not settle"
        );
    }

    let neutral = hover_frame(window, 100., 50.);
    for (x, id) in [(294usize, 1), (1110, 4)] {
        let lifted = hover_frame(window, x as f32, 395.);
        assert_ne!(pixel(&neutral, x, 305), pixel(&lifted, x, 305));
        click(window, x as f32, 395.);
        assert_eq!(selected.try_recv().unwrap(), id);
    }
    app.set_reduced_motion(true);
    let idle = hover_frame(window, 100., 50.);
    let hovered = hover_frame(window, 580., 365.);
    assert_eq!(
        pixel(&idle, 474, 365),
        pixel(&hovered, 474, 365),
        "reduced motion must not enlarge cards"
    );
    capture_hover(&hovered, "reduced-motion");
    app.set_reduced_motion(false);

    // A child TouchArea must forward wheel input to ListView.
    let before_scroll = hover_frame(window, 580., 365.);
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(580., 365.),
        delta_x: 0.,
        delta_y: -420.,
    });
    std::thread::sleep(Duration::from_millis(350));
    let after_scroll = draw(window);
    let different = (330..442)
        .any(|y| (260..440).any(|x| pixel(&before_scroll, x, y) != pixel(&after_scroll, x, y)));
    assert!(
        different,
        "wheel input over a hovered card did not scroll the list"
    );
    capture_hover(&after_scroll, "scroll");
    let _ = hover_frame(window, 100., 50.);
    std::thread::sleep(Duration::from_millis(650));
    draw(window);
    let mut idle_redraws = 0;
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(1220, 790);
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(30));
        platform::update_timers_and_animations();
        if window.draw_if_needed(|renderer| {
            renderer.render(buffer.make_mut_slice(), 1220);
        }) {
            idle_redraws += 1;
        }
    }
    assert!(
        idle_redraws <= 1,
        "unexpected idle redraws: {idle_redraws}/5"
    );
    println!("card-hover settled idle redraws: {idle_redraws}/5");

    app.set_active_section(Section::Settings);
    let setting = hover_frame(window, 100., 50.);
    capture_hover(&setting, "settings-1220");
    window.set_size(PhysicalSize::new(780, 540));
    let setting_small = hover_frame(window, 100., 50.);
    capture_hover(&setting_small, "settings-780");
    app.hide().unwrap();
}

#[test]
fn library_clicks_keyboard_and_saved_profile() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let (sender, events) = channel();
    platform::set_platform(Box::new(TestPlatform(window.clone(), Proxy(sender)))).unwrap();
    let app = AppWindow::new().unwrap();
    let folder = std::env::temp_dir().join(format!(
        "ruststeam-ui-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let profile = folder.join("recovery/profile.txt");
    std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
    let shared = SharedLibrary::default();
    let writer = personal::wire(&app, &shared, folder.join("profile.txt")).unwrap();
    covers::wire(&app, &shared).unwrap();
    {
        let mut catalog = lock_games(&shared);
        catalog.profile_file = Some(profile.clone());
        catalog.editable = true;
        catalog.now = 700;
        for (i, name) in ["Alpha", "Beta", "Север"].iter().enumerate() {
            catalog.games.push(InstalledGame {
                app_id: i as u32 + 1,
                name: name.to_string(),
                install_dir: name.to_string(),
                size_on_disk: 1_073_741_824,
                last_played: Some(100 + i as u64),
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
    draw(&window);
    assert_eq!(app.get_featured_game().name, "Север");
    capture(&window, "spotlight-library-1220");
    window.set_size(PhysicalSize::new(780, 540));
    draw(&window);
    capture(&window, "spotlight-library-780");
    click(&window, 734., 196.);
    assert_eq!(app.get_featured_index(), 1);
    click(&window, 698., 196.);
    assert_eq!(app.get_featured_index(), 0);
    window.set_size(PhysicalSize::new(1220, 790));
    draw(&window);
    // The compact library carousel keeps arrows, play and details at their
    // reachable positions without triggering actions from the game grid.
    let (played, launches) = channel();
    app.on_game_clicked(move |id| played.send(id).unwrap());
    click(&window, 1162., 193.);
    assert_eq!(app.get_featured_index(), 1);
    click(&window, 1126., 193.);
    assert_eq!(app.get_featured_index(), 0);
    click(&window, 324., 188.);
    assert_eq!(launches.try_iter().collect::<Vec<_>>(), [3]);
    click(&window, 470., 188.);
    assert_eq!(app.get_selected_game().app_id, 3);
    assert!(app.get_details_open());
    key(&window, Key::Escape);
    assert!(!app.get_details_open());
    // Details selects the featured game; start the independent navigation
    // scenario on the first grid entry again.
    app.set_game_index(0);
    draw(&window);
    exercise_navigation(&app, &window);
    // Synthetic launch state only. A pending ASTRONEER request cannot be
    // confirmed by a different game's RunningAppID or a successful URL handoff.
    app.set_expected_launch(361420);
    app.set_launch_checks(15);
    observe_launch(&app, Some(440), false);
    assert_eq!(app.get_launch_checks(), 15);
    observe_launch(&app, Some(361420), true);
    assert_eq!(app.get_expected_launch(), 0);
    assert_eq!(app.get_launch_checks(), 0);
    app.set_expected_launch(361420);
    observe_launch(&app, None, true);
    assert_eq!(app.get_expected_launch(), 0);
    assert!(app.get_status_hint().contains("не подтвердил"));
    app.set_status_hint(Default::default());
    // Switching away and back twice must still recheck a running game.
    let (checks, observed) = channel();
    app.on_check_running(move || checks.send(()).unwrap());
    app.set_steam_game_running(true);
    for _ in 0..2 {
        app.set_window_focused(false);
        draw(&window);
        app.set_window_focused(true);
        draw(&window);
    }
    assert_eq!(observed.try_iter().count(), 2);
    app.set_steam_game_running(false);
    app.set_window_focused(false);
    draw(&window);
    app.set_window_focused(true);
    draw(&window);
    assert_eq!(observed.try_iter().count(), 0);
    // The dice opens one of the currently visible games, never launches it.
    app.on_game_clicked(|_| panic!("the dice must not launch a game"));
    click(&window, 1128., 40.);
    assert!(app.get_details_open());
    assert!((1..=3).contains(&app.get_selected_game().app_id));
    // The undimmed background is still modal. Clicking the Favorites tab
    // dismisses details without also navigating to that tab.
    click(&window, 72., 186.);
    assert!(!app.get_details_open());
    assert_eq!(app.get_scope(), Scope::All);
    click(&window, 1128., 40.);
    assert!(app.get_details_open());
    key(&window, Key::Escape);
    assert!(!app.get_details_open());
    // Open the first tile, star it, record a note, then dismiss the overlay.
    click(&window, 320., 400.);
    assert!(app.get_details_open());
    assert_eq!(app.get_selected_game().name, "Alpha");
    draw(&window);
    click(&window, 318., 328.);
    while !app.get_status_hint().starts_with("Избранное сохранено") {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    assert!(Profile::load(&profile).unwrap().favorites.contains(&1));
    click(&window, 417., 535.);
    for letter in "Сохранение № 2".chars() {
        key(&window, letter.to_string().as_str());
    }
    assert_eq!(app.get_note_text(), "Сохранение № 2");
    assert!(app.get_note_present());
    capture(&window, "notes");
    app.invoke_edit(Edit::ToggleNote, 1, "".into());
    assert!(app.get_note_done());
    assert_eq!(app.get_note_text(), "Сохранение № 2");
    assert_eq!(app.get_favorites_count(), 1);
    key(&window, Key::Escape);
    assert!(!app.get_details_open());
    draw(&window);
    click(&window, 72., 186.);
    assert_eq!(app.get_scope(), Scope::Favorites);
    assert_eq!(app.get_game_entries().row_count(), 1);
    click(&window, 80., 144.);
    assert_eq!(app.get_game_entries().row_count(), 3);
    draw(&window);
    click(&window, 867., 41.);
    key(&window, "b");
    assert_eq!(app.get_search_text(), "b");
    assert_eq!(app.get_game_entries().row_count(), 1);
    assert_eq!(app.get_game_entries().row_data(0).unwrap().name, "Beta");
    wire_palette(&app, &shared);
    let palette = |shortcut: &str| {
        window.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Control.into(),
        });
        key(&window, shortcut);
        window.dispatch_event(WindowEvent::KeyReleased {
            text: Key::Control.into(),
        });
        assert!(app.get_palette_open());
    };
    palette("л");
    app.invoke_toggle_palette();
    assert!(!app.get_palette_open());
    app.invoke_toggle_palette();
    assert!(app.get_palette_open());
    key(&window, "zzz");
    key(&window, Key::Return);
    assert!(app.get_palette_open());
    key(&window, Key::Escape);
    key(&window, "e");
    assert_eq!(app.get_search_text(), "be");
    key(&window, Key::Backspace);
    let (send, receive) = channel();
    app.on_game_clicked(move |id| send.send(id).unwrap());
    palette("k");
    key(&window, "фдзрф");
    key(&window, Key::Return);
    assert_eq!(receive.try_iter().collect::<Vec<_>>(), [1]);
    assert!(!app.get_palette_open());
    palette("k");
    key(&window, "chat");
    key(&window, Key::Return);
    assert!(app.get_friends_open());
    key(&window, Key::Escape);
    palette("k");
    key(&window, Key::DownArrow);
    key(&window, Key::DownArrow);
    key(&window, Key::UpArrow);
    key(&window, Key::Return);
    assert_eq!(app.get_scope(), Scope::Favorites);
    palette("k");
    key(&window, Key::Return);
    assert_eq!(app.get_scope(), Scope::All);
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    key(&window, "f");
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    key(&window, "b");
    let launched = Rc::new(std::cell::Cell::new(0));
    let observed = launched.clone();
    app.on_game_clicked(move |id| observed.set(id));
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    key(&window, Key::Return);
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    assert_eq!(launched.get(), 2);
    key(&window, Key::Escape);
    assert_eq!(app.get_game_entries().row_count(), 3);
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    key(&window, "f");
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    key(&window, "с");
    assert_eq!(app.get_game_entries().row_data(0).unwrap().name, "Север");
    key(&window, Key::Return);
    assert!(app.get_details_open());
    assert_eq!(app.get_selected_game().name, "Север");
    key(&window, Key::Escape);
    key(&window, Key::Escape);
    draw(&window);
    assert_eq!(app.get_featured_game().name, "Север");
    // Open sorting, select "last played", and verify order plus persistence.
    click(&window, 992., 261.);
    draw(&window);
    click(&window, 993., 351.);
    assert_eq!(app.get_sort_mode(), 1);
    assert_eq!(app.get_game_entries().row_data(0).unwrap().name, "Север");
    draw(&window);
    // The single + beside the collection heading works without any rows.
    click(&window, 180., 347.);
    assert!(app.get_collection_editor());
    draw(&window);
    for letter in "Вечер".chars() {
        key(&window, letter.to_string().as_str());
    }
    key(&window, Key::Return);
    assert_eq!(app.get_collection_name(), "Вечер");
    assert!(!app.get_collection_editor());
    app.invoke_edit(Edit::Member, 1, "Вечер".into());
    while !Profile::load(&profile)
        .unwrap()
        .collections
        .get("Вечер")
        .is_some_and(|ids| ids.contains(&1))
    {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    assert_eq!(app.get_game_entries().row_count(), 1);
    app.invoke_edit(Edit::Hide, 1, "".into());
    assert_eq!(app.get_game_entries().row_count(), 0);
    app.invoke_edit(Edit::Hide, 1, "".into());
    exercise_home(&app, &window, &shared);
    palette("k");
    key(&window, "главная");
    key(&window, Key::Return);
    assert_eq!(app.get_active_section(), Section::Home);
    app.invoke_nav_clicked(Section::Settings);
    draw(&window);
    click(&window, 975., 214.);
    click(&window, 1098., 264.);
    assert_eq!(app.get_accent_index(), 1);
    click(&window, 1146., 312.);
    key(&window, Key::DownArrow);
    key(&window, Key::DownArrow);
    key(&window, Key::Return);
    assert_eq!(app.get_font_index(), 2);
    app.set_background_index(2);
    app.set_density_index(1);
    app.set_spacing_index(2);
    app.invoke_edit(Edit::Preferences, 0, "".into());
    draw(&window);
    assert_eq!(app.get_layout_mode(), 2);
    app.invoke_transfer_theme(true, Default::default());
    while app.get_theme_busy() {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    let theme = profile.with_file_name("theme.txt");
    assert!(theme.is_file(), "export must follow the active profile");
    app.set_accent_index(3);
    app.invoke_edit(Edit::Preferences, 0, "".into());
    let other = folder.join("Другая тема.txt");
    std::fs::rename(&theme, &other).unwrap();
    dialog::selected(&app, FileTarget::Theme, 0, other.to_str().unwrap().into());
    while app.get_theme_busy() {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    assert_eq!(app.get_accent_index(), 1);
    assert_eq!(app.get_theme_location(), other.to_str().unwrap());
    std::fs::write(&other, "invalid").unwrap();
    dialog::selected(&app, FileTarget::Theme, 0, other.to_str().unwrap().into());
    while app.get_theme_busy() {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    assert!(app.get_theme_message().contains("повреждён"));
    assert_eq!(app.get_accent_index(), 1);
    std::fs::remove_file(other).unwrap();
    app.invoke_edit(Edit::Wallpaper, 0, "bad\tpath.png".into());
    assert!(lock_games(&shared).profile.wallpaper.is_empty());
    app.set_brand_draft("Моя библиотека".into());
    app.set_icon_draft("x".repeat(4097).into());
    app.invoke_edit(Edit::Brand, 0, "".into());
    assert!(lock_games(&shared).profile.brand_icon.is_empty());
    assert!(lock_games(&shared).profile.brand.is_empty());
    let picture = concat!(env!("CARGO_MANIFEST_DIR"), "/ui/ruststeam-64.png");
    let finish_images = || {
        assert!(app.get_art_busy());
        while app.get_art_busy() {
            events.recv_timeout(Duration::from_secs(5)).unwrap()();
        }
    };
    app.set_icon_draft(format!("\"{picture}\"").into());
    app.invoke_edit(Edit::Brand, 0, "".into());
    finish_images();
    assert_eq!(app.get_brand_name(), "Моя библиотека");
    assert_eq!(app.get_icon_draft(), picture);
    app.invoke_edit(Edit::Wallpaper, 0, picture.into());
    finish_images();
    assert_eq!(app.get_wallpaper_path(), picture);
    app.invoke_edit(Edit::Wallpaper, 0, "missing.png".into());
    finish_images();
    assert_eq!(app.get_wallpaper_path(), picture);
    assert!(app.get_status_hint().contains("Фон клиента"));
    // A selected path adds a shortcut. It must not trigger the launch action.
    app.on_game_clicked(|_| panic!("adding a shortcut must not run it"));
    let shortcut = folder.join("Локальная игра.exe");
    std::fs::write(&shortcut, []).unwrap();
    dialog::selected(
        &app,
        FileTarget::Executable,
        0,
        shortcut.to_str().unwrap().into(),
    );
    while !app.get_details_open() {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    assert_eq!(app.get_active_section(), Section::Library);
    assert_eq!(app.get_selected_game().name, "Локальная игра");
    assert_eq!(
        app.get_selected_game().local_path,
        shortcut.to_str().unwrap()
    );
    assert!(!app.get_selected_game().has_played);
    let local_id = app.get_selected_game().app_id;
    assert!(local_id > 0);
    app.invoke_edit(Edit::Favorite, local_id, "".into());
    app.invoke_edit(Edit::Member, local_id, "Вечер".into());
    key(&window, Key::Escape);
    std::fs::remove_file(&shortcut).unwrap();
    app.set_active_section(Section::Library);
    app.invoke_details(1);
    app.set_custom_title("Личная игра".into());
    app.invoke_edit(Edit::Design, 1, "".into());
    assert_eq!(app.get_selected_game().name, "Личная игра");
    assert_eq!(lock_games(&shared).game(1).unwrap().name, "Личная игра");
    app.set_custom_title("".into());
    app.invoke_edit(Edit::Design, 1, "".into());
    assert_eq!(lock_games(&shared).game(1).unwrap().name, "Alpha");
    draw(&window);
    click(&window, 347., 110.);
    draw(&window);
    assert!(app.get_designing());
    app.on_game_clicked(|_| panic!("Enter in the editor must not launch a game"));
    app.set_custom_title("Личная игра".into());
    dialog::selected(&app, FileTarget::Banner, 1, picture.into());
    dialog::selected(&app, FileTarget::Cover, 1, picture.into());
    dialog::selected(&app, FileTarget::Avatar, 1, picture.into());
    dialog::selected(&app, FileTarget::Cover, 2, "wrong-game.png".into());
    assert_eq!(app.get_custom_cover(), picture);
    app.set_custom_logo("broken.png".into());
    app.invoke_edit(Edit::Design, 1, "".into());
    finish_images();
    assert_eq!(app.get_selected_game().name, "Alpha");
    assert!(!lock_games(&shared).profile.designs.contains_key(&1));
    assert!(app.get_status_hint().contains("Логотип игры"));
    app.set_custom_logo(picture.into());
    click(&window, 500., 341.);
    key(&window, Key::Return);
    finish_images();
    assert_eq!(app.get_selected_game().name, "Личная игра");
    draw(&window);
    let art = app.global::<Art>();
    while art.invoke_cached(1).size().width == 0
        || art.invoke_cached(-1).size().width == 0
        || app.get_wallpaper_image().size().width == 0
        || app.get_brand_image().size().width == 0
    {
        events
            .recv_timeout(Duration::from_secs(5))
            .expect("missing image in editor")();
    }
    app.set_status_hint(Default::default());
    capture(&window, "custom-editor");
    window.set_size(PhysicalSize::new(780, 360));
    capture(&window, "custom-editor-small");
    window.set_size(PhysicalSize::new(1220, 790));
    key(&window, Key::Escape);
    assert!(!app.get_details_open());
    // No event loop turn between applying an image and closing the window.
    let final_picture = folder.join("Фон 2.png");
    std::fs::copy(picture, &final_picture).unwrap();
    app.invoke_edit(Edit::Wallpaper, 0, final_picture.to_str().unwrap().into());
    writer.finish();
    let saved = Profile::load(&profile).unwrap();
    assert_eq!(saved.wallpaper, final_picture.to_str().unwrap());
    assert_eq!(saved.brand_icon, picture);
    assert_eq!(saved.brand, "Моя библиотека");
    assert_eq!(
        saved.designs[&1].fields(),
        ["Личная игра", picture, picture, picture, picture]
    );
    std::fs::remove_file(&final_picture).unwrap();
    std::fs::remove_file(&profile).unwrap();
    std::fs::remove_dir(profile.parent().unwrap()).unwrap();
    std::fs::remove_dir(folder).unwrap();
    assert_eq!(saved, lock_games(&shared).profile);
    assert_eq!(saved.notes[&1], "Сохранение № 2");
    assert!(saved.favorites.contains(&1));
    assert!(saved.collections["Вечер"].contains(&1));
    assert!(saved.favorites.contains(&(local_id as u32)));
    assert!(saved.collections["Вечер"].contains(&(local_id as u32)));
    assert_eq!(saved.local_games[&(local_id as u32)].last_played, 0);
    assert_eq!(saved.accent, 1);
    assert_eq!(saved.style.font, 2);
    assert_eq!(saved.style.background, 2);
    assert_eq!(saved.style.density, 1);
    assert_eq!(saved.style.spacing, 2);
    assert_eq!(saved.layout, 2);
    assert_eq!(saved.sort, 1);
    assert_eq!(saved.home.pinned.as_deref(), Some("Вечер"));
    assert_eq!(
        saved.home.blocks()[0],
        (ruststeam::home::Block::Downloads, false)
    );
    assert!(saved.home.open_on_start);
    // Load the saved layout before any games are available on the next start.
    *lock_games(&shared) = Catalog::default();
    app.set_scope(Scope::All);
    personal::initialize(&app, &mut lock_games(&shared), saved);
    assert_eq!(app.get_brand_name(), "Моя библиотека");
    assert_eq!(app.get_wallpaper_draft(), final_picture.to_str().unwrap());
    assert_eq!(app.get_active_section(), Section::Home);
    let restored = app.get_home_data();
    assert_eq!(restored.visible.row_count(), 4);
    assert_eq!(restored.pinned_name, "Вечер");
    assert_eq!(restored.recent.row_count(), 0);
    draw(&window);
    app.invoke_nav_clicked(Section::Library);
    // Keep the native chat rectangle in client pixels at high DPI. The
    // headless harness doesn't wire the WebView, so this stays offline.
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
    window.set_size(PhysicalSize::new(1830, 1185));
    app.set_friends_open(true);
    draw(&window);
    let bounds = app.get_chat_bounds();
    assert_eq!((bounds.top, bounds.width, bounds.height), (96, 570, 1089));
    key(&window, Key::Escape);
    assert!(!app.get_friends_open());
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1. });
    window.set_size(PhysicalSize::new(1220, 790));
    if let Some(directory) = std::env::var_os("RUSTSTEAM_PREVIEW_DIR") {
        preview_local(&app, &shared, &window, &events, directory.into());
    }
    app.hide().unwrap();
    drop(app);
    card_hover_keeps_clicks_and_neighbours_stable(&window);
    #[cfg(windows)]
    storage_workflow(&window, &events);
}

#[cfg(windows)]
fn theme_workflow(app: &AppWindow, window: &MinimalSoftwareWindow, events: &Receiver<Event>) {
    app.set_active_section(Section::Settings);
    window.set_size(PhysicalSize::new(1220, 790));
    app.invoke_open_theme();
    while app.get_fonts_busy() {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    assert!(app.get_theme_editor());
    let choices = app.get_theme_families();
    let first_extra = app.get_basic_fonts().row_count();
    assert!(choices.row_count() > first_extra);
    let selected = choices
        .iter()
        .position(|face| face == "Cambria")
        .unwrap_or(first_extra);
    let family = choices.row_data(selected).unwrap();
    app.set_draft_font(selected as i32);
    app.set_draft_accent("#090A0B".into());
    app.invoke_preview_theme();
    assert!(!app.get_draft_error().is_empty());
    app.invoke_save_theme();
    assert!(app.get_theme_editor());
    assert_eq!(app.get_custom_accent().alpha(), 0);
    key(window, Key::Escape);
    assert!(!app.get_theme_editor());
    assert_eq!(app.get_current_family(), "Segoe UI");
    app.invoke_open_theme();
    assert_eq!(app.get_draft_font(), 0);
    app.set_draft_font(selected as i32);
    app.set_draft_accent("#79DDC2".into());
    app.set_draft_canvas("#0C1A20".into());
    app.invoke_preview_theme();
    draw(window);
    assert!(app.get_draft_error().is_empty());
    capture(window, "theme-builder");
    window.set_size(PhysicalSize::new(780, 360));
    capture(window, "theme-builder-small");
    app.invoke_save_theme();
    assert!(!app.get_theme_editor());
    assert_eq!(app.get_current_family(), family);
    assert_eq!(
        app.get_active_accent(),
        slint::Color::from_rgb_u8(0x79, 0xdd, 0xc2)
    );
    assert_eq!(
        app.get_active_canvas(),
        slint::Color::from_rgb_u8(0x0c, 0x1a, 0x20)
    );
    window.set_size(PhysicalSize::new(1220, 790));
    capture(window, "theme-applied");
    app.invoke_transfer_theme(true, Default::default());
    while app.get_theme_busy() {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    let file = app.get_theme_location();
    let preset =
        ruststeam::profile::ThemePreset::import(std::path::Path::new(file.as_str())).unwrap();
    assert_eq!(preset.custom.family, family.as_str());
    let mut absent = preset.clone();
    absent.custom.family = "Missing RustSteam QA Family".into();
    theme::apply(app, absent);
    assert_eq!(app.get_current_family(), "Segoe UI");
    assert!(!app.get_font_warning().is_empty());
    app.invoke_edit(Edit::Reset, 0, Default::default());
    assert_eq!(app.get_custom_canvas().alpha(), 0);
    assert!(app.get_custom_family().is_empty());
    app.invoke_transfer_theme(false, file);
    while app.get_theme_busy() {
        events.recv_timeout(Duration::from_secs(5)).unwrap()();
    }
    assert_eq!(app.get_current_family(), family);
    assert_eq!(theme::custom(app), preset.custom);
}

#[cfg(windows)]
fn storage_workflow(window: &MinimalSoftwareWindow, events: &Receiver<Event>) {
    use ruststeam::scan::Drive;
    use std::fs;
    let folder = std::env::temp_dir().join(format!("ruststeam-ui-scan-{}", std::process::id()));
    let root = folder.join("volume");
    let profile = folder.join("profile.txt");
    fs::create_dir_all(root.join("Games/Journey")).unwrap();
    fs::write(root.join("Games/Journey/Journey.exe"), b"fixture").unwrap();
    fs::write(root.join("Games/Journey/Journey.pck"), b"assets").unwrap();
    let shared = SharedLibrary::default();
    let app = AppWindow::new().unwrap();
    let writer = personal::wire(&app, &shared, profile.clone()).unwrap();
    app.on_game_clicked(|_| panic!("storage must never launch a game"));
    app.global::<Art>().on_lookup(|id| {
        if id != 1 {
            return Default::default();
        }
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(12, 16);
        pixels.make_mut_slice().fill(Rgb8Pixel::new(18, 142, 255));
        slint::Image::from_rgb8(pixels)
    });
    app.set_editable(true);
    app.set_settings_busy(false);
    app.set_active_section(Section::Storage);
    {
        let mut data = lock_games(&shared);
        data.editable = true;
        data.profile_file = Some(profile.clone());
        data.drives = vec![
            Drive {
                root: root.clone(),
                local: true,
            },
            Drive {
                root: folder.join("empty"),
                local: true,
            },
            Drive {
                root: folder.join("network"),
                local: false,
            },
        ];
        for (i, name) in ["Орбита", "Север", "Порт", "Большая долина", "Маяк"]
            .iter()
            .enumerate()
        {
            data.games.push(InstalledGame {
                app_id: i as u32 + 1,
                name: name.to_string(),
                install_dir: name.to_string(),
                size_on_disk: (5 - i as u64) * 1_073_741_824,
                last_played: None,
                library: root.join("Steam"),
                bytes_to_download: 0,
                state_flags: 4,
                last_updated: 0,
            });
        }
        storage::populate(&app, &data);
    }
    app.show().unwrap();
    window.set_size(PhysicalSize::new(1220, 790));
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    let (details, received) = channel();
    app.on_details(move |id| details.send(id).unwrap());
    let volumes = app.get_storage_groups();
    assert_eq!(volumes.row_count(), 4);
    // Show a representative drive label in screenshots. Restore the temporary
    // folder before sending any scan request to the worker.
    let preview_volume = || {
        let mut volume = volumes.row_data(0).unwrap();
        volume.path = r"C:\".into();
        app.set_storage_groups(slint::ModelRc::new(slint::VecModel::from(vec![volume])));
    };
    preview_volume();
    let base = hover_frame(window, 100., 50.);
    capture_hover(&base, "storage");
    assert!(!app.get_scanning());
    let green = [0x61, 0xd6, 0xac];
    let ys = (70..245)
        .filter(|&y| pixel(&base, 315, y) == green && pixel(&base, 480, y) == green)
        .collect::<Vec<_>>();
    assert!(ys.len() >= 12, "missing first segment");
    let y = ys[ys.len() / 2];
    let hover = hover_frame(window, 315., y as f32);
    assert_ne!(pixel(&base, 320, y - 9), pixel(&hover, 320, y - 9));
    assert_eq!(pixel(&base, 700, y), pixel(&hover, 700, y));
    let button = PointerEventButton::Left;
    for x in [270., 1160.] {
        let position = LogicalPosition::new(x, y as f32);
        let before = hover_frame(window, x, y as f32);
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        draw(window);
        std::thread::sleep(Duration::from_millis(390));
        draw(window);
        std::thread::sleep(Duration::from_millis(170));
        let tip = draw(window);
        capture_hover(
            &tip,
            if x < 500. {
                "storage-left"
            } else {
                "storage-right"
            },
        );
        let changed = (y + 24..y + 98)
            .flat_map(|row| (240..1190).map(move |col| (row, col)))
            .filter(|&(row, col)| pixel(&before, col, row) != pixel(&tip, col, row))
            .count();
        assert!(changed > 5000, "missing long-press preview: {changed}");
        if x < 500. {
            assert_eq!(
                pixel(&tip, 266, y + 52),
                [18, 142, 255],
                "preview must display cover art"
            );
        }
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        draw(window);
        assert!(received.try_recv().is_err(), "a hold also opened details");
        let after = hover_frame(window, x, y as f32);
        assert_eq!(
            pixel(&after, x as usize, y + 43),
            pixel(&before, x as usize, y + 43)
        );
    }
    // Moving away from the pressed segment must cancel the preview even
    // when the original button is released over another part of the window.
    let position = LogicalPosition::new(315., y as f32);
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    let away = LogicalPosition::new(320., 45.);
    window.dispatch_event(WindowEvent::PointerMoved { position: away });
    draw(window);
    std::thread::sleep(Duration::from_millis(395));
    draw(window);
    let cancelled = hover_frame(window, away.x, away.y);
    assert_eq!(pixel(&base, 266, y + 52), pixel(&cancelled, 266, y + 52));
    window.dispatch_event(WindowEvent::PointerReleased {
        position: away,
        button,
    });
    assert!(received.try_recv().is_err());
    click(window, 315., y as f32);
    assert_eq!(received.try_recv().unwrap(), 1);
    click(window, 1160., y as f32);
    assert_eq!(received.try_recv().unwrap(), 5);
    // No whole pixel in the original proportional chart belonged to these
    // neighbouring titles. The last title has an unknown size.
    {
        let mut data = lock_games(&shared);
        for (game, bytes) in data.games.iter_mut().zip([1 << 40, 1024, 2, 1, 0]) {
            game.size_on_disk = bytes;
        }
        storage::populate(&app, &data);
    }
    let colors = [
        green,
        [0x77, 0xaf, 0xff],
        [0xcc, 0x99, 0xff],
        [0xe6, 0xb3, 0x6f],
        [0xf1, 0x8f, 0xa7],
    ];
    for width in [1220, 780, 1440] {
        window.set_size(PhysicalSize::new(width, 790));
        let frame = hover_frame(window, 100., 50.);
        // The narrow reference ruler can span the entire width. Take
        // the middle of the colored rows to hit the actual controls.
        let bands: Vec<_> = (70..245)
            .filter(|&row| {
                (0..width as usize)
                    .filter(|&x| pixel(&frame, x, row) == green)
                    .count()
                    > width as usize / 3
            })
            .collect();
        assert!(!bands.is_empty());
        let row = bands[bands.len() / 2];
        let mut centers = Vec::new();
        for (rank, color) in colors.iter().enumerate() {
            let xs: Vec<_> = (0..width as usize)
                .filter(|&x| pixel(&frame, x, row) == *color)
                .collect();
            assert!(!xs.is_empty(), "unreachable rank {rank}, width {width}");
            let left = xs[0];
            let right = *xs.last().unwrap();
            assert!(right - left >= 12, "tiny segment {rank} at {width}");
            let x = ((left + right) / 2) as f32;
            centers.push(x);
            let hovered = hover_frame(window, x, row as f32);
            assert_ne!(pixel(&frame, left, row), pixel(&hovered, left, row));
            click(window, x, row as f32);
            assert_eq!(received.try_recv().unwrap(), rank as i32 + 1);
            assert!(received.try_recv().is_err());
        }
        key(window, Key::Home);
        for id in 1..=5 {
            if id > 1 {
                key(window, Key::RightArrow);
            }
            key(window, Key::Return);
            assert_eq!(received.try_recv().unwrap(), id);
        }
        key(window, Key::LeftArrow);
        key(window, " ");
        assert_eq!(received.try_recv().unwrap(), 4);
        let from = LogicalPosition::new(centers[2], row as f32);
        let to = LogicalPosition::new(centers[3], row as f32);
        window.dispatch_event(WindowEvent::PointerPressed {
            position: from,
            button,
        });
        window.dispatch_event(WindowEvent::PointerMoved { position: to });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: to,
            button,
        });
        draw(window);
        assert!(received.try_recv().is_err(), "drag selected a neighbour");
    }
    window.set_size(PhysicalSize::new(1220, 790));
    draw(window);
    let wait = || {
        while app.get_scanning() || app.get_adding_found() {
            events.recv_timeout(Duration::from_secs(5)).unwrap()();
        }
    };
    app.set_storage_groups(volumes.clone());
    draw(window);
    click(window, 1110., 110.);
    assert!(app.get_scanning());
    draw(window);
    click(window, 1110., 110.);
    assert!(app.get_stopping_scan());
    wait();
    assert_eq!(app.get_found_games().row_count(), 0);
    assert!(app.get_scan_message().contains("отменён"));
    app.invoke_start_scan();
    select_section(&app, Section::Settings);
    assert!(app.get_stopping_scan());
    wait();
    assert_eq!(app.get_found_games().row_count(), 0);
    select_section(&app, Section::Storage);
    draw(window);
    click(window, 1110., 110.);
    assert!(app.get_scanning());
    wait();
    assert_eq!(app.get_found_games().row_count(), 1);
    assert!(lock_games(&shared).profile.local_games.is_empty());
    assert_eq!(app.get_found_games().row_data(0).unwrap().evidence, "Godot");
    let found = app.get_found_games();
    let mut example = found.row_data(0).unwrap();
    assert!(PathBuf::from(example.path.as_str()).starts_with(&root));
    example.path = r"C:\Games\Journey\Journey.exe".into();
    preview_volume();
    app.set_found_games(slint::ModelRc::new(slint::VecModel::from(vec![example])));
    capture(window, "storage-review");
    window.set_size(PhysicalSize::new(780, 360));
    capture(window, "storage-review-compact");
    window.set_size(PhysicalSize::new(1220, 790));
    app.set_found_games(found);
    app.set_storage_groups(volumes.clone());
    app.invoke_accept_found(-1);
    assert!(!app.get_adding_found());
    draw(window);
    click(window, 1140., 366.);
    assert!(app.get_adding_found());
    app.invoke_accept_found(0);
    wait();
    assert_eq!(
        app.get_found_games().row_count(),
        0,
        "{}",
        app.get_scan_message()
    );
    assert_eq!(lock_games(&shared).profile.local_games.len(), 1);
    app.invoke_start_scan();
    wait();
    assert_eq!(app.get_found_games().row_count(), 0);
    app.invoke_dismiss_scan();
    app.set_storage_index(1);
    storage::populate(&app, &lock_games(&shared));
    assert_eq!(app.get_storage_index(), 1);
    assert_eq!(storage::selected(&app).unwrap().items.row_count(), 0);
    window.set_size(PhysicalSize::new(780, 360));
    capture(window, "storage-small");
    app.set_storage_index(2);
    app.invoke_start_scan();
    assert!(!app.get_scanning());
    theme_workflow(&app, window, events);
    app.hide().unwrap();
    writer.finish();
    let saved = Profile::load(&profile).unwrap();
    assert_eq!(saved.custom, theme::custom(&app));
    assert_eq!(saved.local_games.len(), 1);
    assert_eq!(saved.local_games.values().next().unwrap().size_on_disk, 13);
    fs::remove_dir_all(&folder).unwrap();
}

fn capture(window: &MinimalSoftwareWindow, name: &str) {
    if let Some(dir) = std::env::var_os("RUSTSTEAM_ROADMAP_PREVIEW_DIR") {
        draw(window);
        std::thread::sleep(Duration::from_millis(130));
        let frame = draw(window);
        std::fs::create_dir_all(&dir).unwrap();
        image::save_buffer(
            PathBuf::from(dir).join(format!("{name}.png")),
            frame.as_bytes(),
            frame.width(),
            frame.height(),
            image::ColorType::Rgb8,
        )
        .unwrap();
    }
}

fn exercise_navigation(app: &AppWindow, window: &MinimalSoftwareWindow) {
    let (send, receive) = channel();
    app.on_game_clicked(move |id| send.send(id).unwrap());
    app.set_window_focused(true);
    assert!(!app.get_controller_active());
    assert_eq!(app.get_focused_id(), 1);
    key(window, Key::RightArrow);
    for mode in [1, 2, 3] {
        key(window, Key::F6);
        draw(window);
        assert_eq!(app.get_layout_mode(), mode);
        assert_eq!(app.get_focused_id(), 2);
    }
    capture(window, "couch");
    assert!(app.get_controller_active());
    key(window, Key::Return);
    assert_eq!(app.get_selected_game().app_id, 2);
    window.dispatch_event(WindowEvent::KeyPressRepeated {
        text: Key::Return.into(),
    });
    assert!(receive.try_recv().is_err());
    key(window, Key::Return);
    window.dispatch_event(WindowEvent::KeyPressRepeated {
        text: Key::Return.into(),
    });
    assert_eq!(receive.try_iter().collect::<Vec<_>>(), [2]);
    app.invoke_controller_input(PadAction::Back);
    assert!(!app.get_details_open());
    app.set_window_focused(false);
    assert!(!app.get_controller_active());
    app.invoke_controller_input(PadAction::Confirm);
    assert!(!app.get_details_open());
    app.set_window_focused(true);
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
    window.set_size(PhysicalSize::new(1170, 540));
    draw(window);
    assert_eq!(app.get_game_columns(), 1);
    app.invoke_controller_input(PadAction::Down);
    assert_eq!(app.get_focused_id(), 3);
    capture(window, "couch-narrow");
    app.invoke_controller_input(PadAction::Confirm);
    platform::update_timers_and_animations();
    assert!(app.get_details_open());
    app.invoke_controller_input(PadAction::Confirm);
    assert_eq!(receive.try_iter().collect::<Vec<_>>(), [3]);
    app.invoke_controller_input(PadAction::Back);
    app.invoke_controller_input(PadAction::NextView);
    assert_eq!(app.get_layout_mode(), 0);
    assert!(app.get_controller_active());
    app.invoke_controller_input(PadAction::Back);
    assert!(!app.get_controller_active());
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1. });
    window.set_size(PhysicalSize::new(1220, 790));
    key(window, Key::Home);
    draw(window);
}

// Exercise the real navigation path, without starting a manifest scan or WebView.
fn exercise_home(app: &AppWindow, window: &MinimalSoftwareWindow, shared: &SharedLibrary) {
    let weak = app.as_weak();
    app.on_nav_clicked(move |section| select_section(&weak.unwrap(), section));
    app.set_status_hint(Default::default());
    app.set_pending_updates(0);
    lock_games(shared).remaining.insert(99, 2_147_483_648);
    click(window, 74., 98.);
    assert_eq!(app.get_active_section(), Section::Home);
    let home = app.get_home_data();
    assert_eq!(home.visible.row_count(), 5);
    assert_eq!(home.recent.row_count(), 3);
    assert_eq!(home.recent.row_data(0).unwrap().app_id, 3);
    assert_eq!(home.notes.row_data(0).unwrap().text, "Сохранение № 2");
    assert!(home.notes.row_data(0).unwrap().done);
    app.invoke_edit(Edit::ToggleNote, 1, "".into());
    assert!(!app.get_home_data().notes.row_data(0).unwrap().done);
    assert!(home.downloads.contains("2.0 GB"));
    let render = |name: &str| {
        draw(window);
        if let Some(dir) = std::env::var_os("RUSTSTEAM_HOME_PREVIEW_DIR") {
            std::thread::sleep(Duration::from_millis(130));
            let frame = draw(window);
            std::fs::create_dir_all(&dir).unwrap();
            image::save_buffer(
                PathBuf::from(dir).join(format!("{name}.png")),
                frame.as_bytes(),
                frame.width(),
                frame.height(),
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
    };
    render("home");
    let (send, receive) = channel();
    app.on_game_clicked(move |id| send.send(id).unwrap());
    click(window, 325., 245.);
    assert_eq!(receive.try_iter().collect::<Vec<_>>(), [3]);
    click(window, 1095., 344.);
    assert_eq!(app.get_active_section(), Section::Downloads);
    app.invoke_nav_clicked(Section::Home);
    draw(window);
    click(window, 1100., 430.);
    assert!(app.get_friends_open());
    key(window, Key::Escape);
    assert!(!app.get_friends_open());
    draw(window);
    click(window, 560., 568.);
    assert!(app.get_details_open());
    assert_eq!(app.get_selected_game().app_id, 1);
    app.invoke_edit(Edit::DeleteNote, 1, "".into());
    assert!(app.get_note_text().is_empty());
    assert!(!app.get_note_present());
    assert_eq!(app.get_home_data().notes.row_count(), 0);
    app.invoke_edit(Edit::Note, 1, "Продолжить игру".into());
    key(window, Key::Escape);
    assert_eq!(
        app.get_home_data().notes.row_data(0).unwrap().text,
        "Продолжить игру"
    );
    app.invoke_edit(Edit::Note, 1, "Сохранение № 2".into());
    app.invoke_rebuild();
    draw(window);
    click(window, 1070., 40.);
    assert!(app.get_editing_home());
    render("editor");
    click(window, 330., 530.);
    assert_eq!(app.get_home_data().pinned.row_data(0).unwrap().app_id, 1);
    key(window, Key::Escape);
    assert!(!app.get_editing_home());
    render("pinned");
    click(window, 1100., 650.);
    assert_eq!(app.get_active_section(), Section::Library);
    assert_eq!(app.get_scope(), Scope::Collection);
    assert_eq!(app.get_collection_name(), "Вечер");
    app.invoke_edit(Edit::Delete, 0, "Вечер".into());
    app.invoke_nav_clicked(Section::Home);
    assert!(app.get_home_data().pinned_name.is_empty());
    draw(window);
    click(window, 1110., 650.);
    assert!(app.get_collection_editor());
    draw(window);
    key(window, "Вечер");
    key(window, Key::Return);
    assert_eq!(app.get_active_section(), Section::Home);
    assert_eq!(app.get_home_data().pinned_name, "Вечер");
    app.invoke_edit(Edit::Member, 1, "Вечер".into());
    window.set_size(PhysicalSize::new(780, 360));
    render("small");
    app.set_show_hero(false);
    render("list-small");
    app.set_show_hero(true);
    app.set_editing_home(true);
    render("editor-small");
    app.set_editing_home(false);
    window.set_size(PhysicalSize::new(1220, 790));
    app.invoke_edit(Edit::Hide, 1, "".into());
    let home = app.get_home_data();
    assert_eq!(home.recent.row_count(), 2);
    assert_eq!(home.notes.row_count(), 0);
    assert_eq!(home.pinned.row_count(), 0);
    app.invoke_edit(Edit::Hide, 1, "".into());
    app.set_status_hint(Default::default());
    for index in 0..5 {
        app.invoke_edit(Edit::ToggleBlock, index, "".into());
    }
    assert_eq!(app.get_home_data().visible.row_count(), 0);
    render("empty");
    click(window, 1070., 40.);
    draw(window);
    click(window, 1000., 40.);
    assert_eq!(app.get_home_data().visible.row_count(), 5);
    assert!(app.get_home_data().pinned_name.is_empty());
    draw(window);
    click(window, 330., 530.);
    click(window, 1108., 205.);
    let first = app.get_home_data().blocks.row_data(0).unwrap();
    assert_eq!(first.kind, HomeKind::Downloads);
    draw(window);
    click(window, 1055., 136.);
    assert_eq!(app.get_home_data().visible.row_count(), 4);
    click(window, 1150., 602.);
    assert!(app.get_home_data().open_on_start);
    render("configured");
    click(window, 1095., 40.);
    assert!(!app.get_editing_home());
    assert!(receive.try_recv().is_err());
    app.invoke_nav_clicked(Section::Library);
    assert_eq!(app.get_home_data().blocks.row_count(), 0);
}

fn preview_local(
    app: &AppWindow,
    shared: &SharedLibrary,
    window: &MinimalSoftwareWindow,
    events: &Receiver<Event>,
    directory: PathBuf,
) {
    std::fs::create_dir_all(&directory).unwrap();
    let settings = Settings::load(&settings_file_path()).unwrap();
    let folders = discover_for_settings(&settings).unwrap();
    {
        let mut catalog = lock_games(shared);
        catalog.profile = Profile::default();
        personal::apply(app, &catalog.profile);
        catalog.root = folders.steam_root;
        let scan = scan_library(&folders.libraries);
        catalog.games = scan.games;
        catalog.remaining = scan.remaining;
        catalog.running = running_app_id();
        catalog.now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        app.set_steam_root_text(path_text(catalog.root.as_deref()));
        storage::populate(app, &catalog);
        personal::reset_art(app, &catalog);
    }
    app.set_status_hint(Default::default());
    app.set_scope(Scope::All);
    app.set_collection_name(Default::default());
    app.invoke_rebuild();
    let render = |name: &str| {
        draw(window);
        while let Ok(event) = events.recv_timeout(Duration::from_millis(300)) {
            event();
        }
        let buffer = draw(window);
        image::save_buffer(
            directory.join(format!("{name}.png")),
            buffer.as_bytes(),
            buffer.width(),
            buffer.height(),
            image::ColorType::Rgb8,
        )
        .unwrap();
    };
    render("library");
    if app.get_game_entries().row_count() > 0 {
        app.invoke_details(app.get_featured_game().app_id);
        render("details");
        app.set_details_open(false);
    }
    if app.get_featured_games().row_count() > 1 {
        app.set_featured_index(1);
        app.set_accent_index(2);
        app.set_palette_index(1);
        render("midnight");
        app.set_featured_index(0);
        app.set_accent_index(0);
        app.set_palette_index(0);
    }
    app.set_active_section(Section::Settings);
    render("settings");
    app.set_active_section(Section::Storage);
    render("storage");
    app.set_active_section(Section::Downloads);
    show_download_queue(
        app,
        &DownloadQueue {
            active: vec![ActiveDownload {
                app_id: 0,
                name: "Пример загрузки".into(),
                library: PathBuf::new(),
                downloaded_bytes: 6_442_450_944,
                total_bytes: 8_589_934_592,
            }],
            waiting: vec![ruststeam::steam::downloads::PendingUpdate {
                app_id: 0,
                name: "Пример обновления".into(),
            }],
        },
    );
    render("downloads-sample");
    app.set_active_section(Section::Storage);
    window.set_size(PhysicalSize::new(780, 360));
    render("storage-small");
    app.set_active_section(Section::Library);
    render("small");
    app.set_layout_mode(1);
    render("list");
    app.set_layout_mode(2);
    render("compact");
}

#[path = "dice_test.rs"]
mod dice_test;
