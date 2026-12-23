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

#[test]
fn library_clicks_keyboard_and_saved_profile() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let (sender, events) = channel();
    platform::set_platform(Box::new(TestPlatform(window.clone(), Proxy(sender)))).unwrap();
    let app = AppWindow::new().unwrap();
    let profile = std::env::temp_dir().join(format!("ruststeam-ui-{}.txt", std::process::id()));
    let shared = SharedLibrary::default();
    let writer = personal::wire(&app, &shared, profile.clone()).unwrap();
    covers::wire(&app).unwrap();
    {
        let mut catalog = lock_games(&shared);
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
    // Open the first tile, star it, record a note, then dismiss the overlay.
    click(&window, 320., 400.);
    assert!(app.get_details_open());
    assert_eq!(app.get_selected_game().name, "Alpha");
    draw(&window);
    click(&window, 423., 307.);
    click(&window, 417., 500.);
    for letter in "Сохранение № 2".chars() {
        key(&window, letter.to_string().as_str());
    }
    assert_eq!(app.get_note_text(), "Сохранение № 2");
    assert_eq!(app.get_favorites_count(), 1);
    key(&window, Key::Escape);
    assert!(!app.get_details_open());
    draw(&window);
    click(&window, 72., 142.);
    assert_eq!(app.get_scope(), Scope::Favorites);
    assert_eq!(app.get_game_entries().row_count(), 1);
    click(&window, 80., 100.);
    assert_eq!(app.get_game_entries().row_count(), 3);
    draw(&window);
    click(&window, 867., 41.);
    key(&window, "b");
    assert_eq!(app.get_search_text(), "b");
    assert_eq!(app.get_game_entries().row_count(), 1);
    assert_eq!(app.get_game_entries().row_data(0).unwrap().name, "Beta");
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
    click(&window, 992., 349.);
    draw(&window);
    click(&window, 993., 439.);
    assert_eq!(app.get_sort_mode(), 1);
    assert_eq!(app.get_game_entries().row_data(0).unwrap().name, "Север");
    draw(&window);
    click(&window, 85., 352.);
    assert!(app.get_collection_editor());
    draw(&window);
    for letter in "Вечер".chars() {
        key(&window, letter.to_string().as_str());
    }
    key(&window, Key::Return);
    assert_eq!(app.get_collection_name(), "Вечер");
    assert!(!app.get_collection_editor());
    app.invoke_edit(Edit::Member, 1, "Вечер".into());
    assert_eq!(app.get_game_entries().row_count(), 1);
    app.invoke_edit(Edit::Hide, 1, "".into());
    assert_eq!(app.get_game_entries().row_count(), 0);
    app.invoke_edit(Edit::Hide, 1, "".into());
    app.set_active_section(Section::Settings);
    draw(&window);
    click(&window, 975., 214.);
    click(&window, 1098., 264.);
    assert_eq!(app.get_accent_index(), 1);
    assert_eq!(app.get_layout_mode(), 2);
    app.set_active_section(Section::Library);
    writer.finish();
    let saved = Profile::load(&profile).unwrap();
    std::fs::remove_file(profile).unwrap();
    assert_eq!(saved, lock_games(&shared).profile);
    assert_eq!(saved.notes[&1], "Сохранение № 2");
    assert_eq!(saved.accent, 1);
    assert_eq!(saved.layout, 2);
    assert_eq!(saved.sort, 1);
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
        catalog.games = scan_installed_games(&folders.libraries);
        catalog.running = running_app_id();
        catalog.now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        app.set_steam_root_text(path_text(catalog.root.as_deref()));
        storage::populate(app, &catalog.games);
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
