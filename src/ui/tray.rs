//! Notification area for the single Windows main window. No polling thread.
//! Native callbacks enqueue work, never borrow Slint across a nested Windows menu.
use super::{dialog, lock_games, AppWindow, Catalog, SharedLibrary};
use slint::{CloseRequestResponse, ComponentHandle};
use std::cell::Cell;
use std::rc::Rc;

const HOME: u32 = 10;
const LIBRARY: u32 = 11;
const EXIT: u32 = 12;

pub(super) fn recent(catalog: &Catalog) -> Vec<(u32, String)> {
    let visible = catalog
        .games
        .iter()
        .filter(|g| !catalog.profile.hidden.contains(&g.app_id));
    // This menu is strictly chronological, regardless of streak ranking.
    ruststeam::home::recent_games(visible, &Default::default())
        .into_iter()
        .take(3)
        .map(|game| (game.app_id, menu_title(&game.name)))
        .collect()
}

fn menu_title(name: &str) -> String {
    let mut chars = name.chars();
    let mut text: String = chars
        .by_ref()
        .take(55)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text.replace('&', "&&")
}

pub(super) struct Tray {
    app: slint::Weak<AppWindow>,
    games: SharedLibrary,
    hwnd: Cell<isize>,
    menu_open: Cell<bool>,
}

thread_local! {
    static CURRENT: Cell<std::rc::Weak<Tray>> = const { Cell::new(std::rc::Weak::new()) };
}

pub(super) fn wire(app: &AppWindow, games: &SharedLibrary) -> Rc<Tray> {
    let tray = Rc::new(Tray {
        app: app.as_weak(),
        games: games.clone(),
        hwnd: Cell::new(0),
        menu_open: Cell::new(false),
    });
    CURRENT.set(Rc::downgrade(&tray));
    let state = tray.clone();
    app.on_tray_changed(move |enabled| {
        if enabled {
            if let Some(app) = state.app.upgrade() {
                state.enable(&app);
            }
        } else {
            state.detach();
        }
    });
    let state = tray.clone();
    app.window().on_close_requested(move || {
        let Some(app) = state.app.upgrade() else {
            return CloseRequestResponse::HideWindow;
        };
        if !app.get_tray_enabled() {
            state.detach();
            return CloseRequestResponse::HideWindow;
        }
        if state.enable(&app) {
            app.set_in_tray(true);
            app.set_window_focused(false);
            native::hide(state.hwnd.get());
        }
        // Keep the Slint window and its HWND alive, even if adding the icon
        // failed. Never hide the last accessible surface on failure.
        CloseRequestResponse::KeepWindowShown
    });
    tray
}

impl Tray {
    fn enable(&self, app: &AppWindow) -> bool {
        if self.hwnd.get() != 0 {
            return true;
        }
        if let Some(hwnd) = dialog::native::owner(app) {
            if native::attach(hwnd) {
                self.hwnd.set(hwnd);
                return true;
            }
        }
        app.set_status_hint(
            "Значок трея недоступен. Отключите сворачивание в настройках, чтобы выйти.".into(),
        );
        false
    }

    fn detach(&self) {
        let hwnd = self.hwnd.replace(0);
        if hwnd != 0 {
            native::detach(hwnd);
        }
    }

    fn handle(&self, hwnd: isize, event: native::Event) {
        if hwnd != self.hwnd.get() {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        match event {
            native::Event::Restart => {
                self.detach();
                if !self.enable(&app) {
                    self.restore(&app, hwnd);
                }
            }
            native::Event::Restore => self.restore(&app, hwnd),
            native::Event::Menu(x, y) => {
                if self.menu_open.replace(true) {
                    return;
                }
                let entries = recent(&lock_games(&self.games));
                let command = native::menu(hwnd, x, y, &entries);
                self.menu_open.set(false);
                if self.hwnd.get() != hwnd {
                    return;
                }
                match command {
                    Some(EXIT) => {
                        self.detach();
                        if slint::quit_event_loop().is_err() {
                            self.restore(&app, hwnd);
                        }
                    }
                    Some(id @ (HOME | LIBRARY)) => {
                        self.restore(&app, hwnd);
                        app.invoke_tray_section(id == HOME);
                    }
                    Some(index @ 1..=3) => {
                        if let Some((id, _)) = entries.get(index as usize - 1) {
                            self.restore(&app, hwnd);
                            app.invoke_game_clicked(*id as i32);
                        }
                    }
                    None => self.restore(&app, hwnd),
                    _ => {}
                }
            }
        }
    }

    fn restore(&self, app: &AppWindow, hwnd: isize) {
        app.set_in_tray(false);
        native::show(hwnd);
        app.window().request_redraw();
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.detach();
    }
}

mod native {
    use super::{CURRENT, EXIT, HOME, LIBRARY};
    use std::cell::Cell;

    // Win64 NOTIFYICONDATAW, including the unused balloon and GUID fields.
    #[repr(C)]
    struct Icon {
        size: u32,
        hwnd: isize,
        id: u32,
        flags: u32,
        message: u32,
        icon: isize,
        tip: [u16; 128],
        state: u32,
        state_mask: u32,
        info: [u16; 256],
        version: u32,
        title: [u16; 64],
        info_flags: u32,
        guid: [u8; 16],
        balloon: isize,
    }
    const _: () = assert!(size_of::<Icon>() == 976);
    const CALLBACK: u32 = 0x8000 + 0x52a;
    const SUBCLASS: usize = 0x5253;
    type Proc = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn Shell_NotifyIconW(action: u32, data: *const Icon) -> i32;
    }
    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(hwnd: isize, callback: Proc, id: usize, data: usize) -> i32;
        fn RemoveWindowSubclass(hwnd: isize, callback: Proc, id: usize) -> i32;
        fn DefSubclassProc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn LoadIconW(module: isize, name: *const u16) -> isize;
        fn CreatePopupMenu() -> isize;
        fn AppendMenuW(menu: isize, flags: u32, id: usize, text: *const u16) -> i32;
        fn TrackPopupMenu(
            menu: isize,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            hwnd: isize,
            rect: *const std::ffi::c_void,
        ) -> i32;
        fn DestroyMenu(menu: isize) -> i32;
        fn PostMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
    }

    thread_local! { static RESTART: Cell<u32> = const { Cell::new(0) }; }

    pub(super) enum Event {
        Restore,
        Menu(i32, i32),
        Restart,
    }

    unsafe extern "system" fn message(
        hwnd: isize,
        msg: u32,
        w: usize,
        l: isize,
        _: usize,
        _: usize,
    ) -> isize {
        let event = if msg == CALLBACK && ((l >> 16) & 0xffff) == 1 {
            match l & 0xffff {
                0x400 | 0x401 => Some(Event::Restore), // NIN_SELECT / NIN_KEYSELECT
                0x7b => Some(Event::Menu(w as i16 as i32, (w >> 16) as i16 as i32)),
                _ => None,
            }
        } else if msg != 0 && RESTART.try_with(Cell::get).ok() == Some(msg) {
            Some(Event::Restart)
        } else {
            None
        };
        if let Some(event) = event {
            let _ = slint::invoke_from_event_loop(move || {
                let current = CURRENT.take();
                let tray = current.upgrade();
                CURRENT.set(current);
                if let Some(tray) = tray {
                    tray.handle(hwnd, event);
                }
            });
            if msg == CALLBACK {
                return 0;
            }
        }
        // SAFETY: forward the original subclass callback arguments unchanged.
        unsafe { DefSubclassProc(hwnd, msg, w, l) }
    }

    fn icon(hwnd: isize) -> Icon {
        // SAFETY: this C structure contains only integers and integer arrays.
        let mut data: Icon = unsafe { std::mem::zeroed() };
        data.size = size_of::<Icon>() as u32;
        data.hwnd = hwnd;
        data.id = 1;
        data
    }

    pub(super) fn attach(hwnd: isize) -> bool {
        let mut data = icon(hwnd);
        data.flags = 1 | 2 | 4 | 128; // MESSAGE, ICON, TIP, SHOWTIP
        data.message = CALLBACK;
        data.version = 4;
        for (slot, unit) in data.tip.iter_mut().zip("RustSteam".encode_utf16()) {
            *slot = unit;
        }
        let name: Vec<_> = "TaskbarCreated".encode_utf16().chain([0]).collect();
        // SAFETY: main thread owns hwnd, callback has static lifetime, no user
        // pointers are retained. Resource 1 is the shared executable icon.
        unsafe {
            let restart = RegisterWindowMessageW(name.as_ptr());
            RESTART.set(restart);
            data.icon = LoadIconW(
                GetModuleHandleW(std::ptr::null()),
                std::ptr::without_provenance(1),
            );
            if restart == 0 || data.icon == 0 || SetWindowSubclass(hwnd, message, SUBCLASS, 0) == 0
            {
                return false;
            }
            if Shell_NotifyIconW(0, &data) != 0 && Shell_NotifyIconW(4, &data) != 0 {
                return true;
            }
        }
        detach(hwnd);
        false
    }

    pub(super) fn detach(hwnd: isize) {
        // SAFETY: delete only our own icon and the matching subclass.
        unsafe {
            Shell_NotifyIconW(2, &icon(hwnd));
            RemoveWindowSubclass(hwnd, message, SUBCLASS);
        }
    }

    pub(super) fn hide(hwnd: isize) {
        // SAFETY: the live window belongs to this thread.
        unsafe {
            ShowWindow(hwnd, 0);
        }
    }

    pub(super) fn show(hwnd: isize) {
        // SAFETY: use SW_RESTORE only for a minimized window to preserve maximization.
        unsafe {
            ShowWindow(hwnd, if IsIconic(hwnd) != 0 { 9 } else { 5 });
            SetForegroundWindow(hwnd);
        }
    }

    pub(super) fn menu(hwnd: isize, x: i32, y: i32, entries: &[(u32, String)]) -> Option<u32> {
        // SAFETY: each label is copied synchronously. TrackPopupMenu returns
        // the selected command directly, and the owned menu is always freed.
        unsafe {
            let handle = CreatePopupMenu();
            if handle == 0 {
                return None;
            }
            let append = |id: u32, text: &str| {
                let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
                AppendMenuW(
                    handle,
                    if id == 0 { 0x800 } else { 0 },
                    id as usize,
                    wide.as_ptr(),
                ) != 0
            };
            let ok = entries
                .iter()
                .enumerate()
                .all(|(i, (_, name))| append(i as u32 + 1, name))
                && (entries.is_empty() || append(0, ""))
                && append(HOME, "Главная")
                && append(LIBRARY, "Библиотека")
                && append(0, "")
                && append(EXIT, "Выйти");
            let selected = ok.then(|| {
                SetForegroundWindow(hwnd);
                let id = TrackPopupMenu(handle, 0x182, x, y, 0, hwnd, std::ptr::null());
                PostMessageW(hwnd, 0, 0, 0);
                id as u32
            });
            DestroyMenu(handle);
            selected
        }
    }
}
