//! The Windows common dialog is synchronous, so only the picker thread calls it.
use super::{AppWindow, FileTarget};
use slint::ComponentHandle;
use std::path::Path;

pub(super) fn wire(app: &AppWindow) {
    let weak = app.as_weak();
    app.on_browse_file(move |target| {
        let Some(app) = weak.upgrade() else { return };
        if app.get_file_busy() || !app.get_editable() {
            return;
        }
        let owner = match native::owner(&app) {
            Some(handle) => handle,
            None => {
                app.set_status_hint("Окно выбора файла недоступно.".into());
                return;
            }
        };
        let id = app.get_selected_game().app_id;
        let initial = (target == FileTarget::Theme)
            .then(|| {
                Path::new(app.get_theme_location().as_str())
                    .parent()
                    .map(Path::to_owned)
            })
            .flatten();
        let ui = app.as_weak();
        app.set_file_busy(true);
        let task = std::thread::Builder::new()
            .name("file-picker".into())
            .spawn(move || {
                let result = native::choose(owner, target, initial.as_deref());
                let _ = ui.upgrade_in_event_loop(move |app| {
                    app.set_file_busy(false);
                    match result {
                        Ok(Some(file)) => selected(&app, target, id, file),
                        Ok(None) => {}
                        Err(error) => app.set_status_hint(error.into()),
                    }
                });
            });
        if let Err(error) = task {
            app.set_file_busy(false);
            app.set_status_hint(format!("Не удалось открыть диалог: {error}").into());
        }
    });
}

pub(super) fn selected(app: &AppWindow, target: FileTarget, id: i32, file: String) {
    match target {
        FileTarget::Executable => app.invoke_add_local(file.into()),
        FileTarget::Theme => app.invoke_transfer_theme(false, file.into()),
        FileTarget::Wallpaper => app.set_wallpaper_draft(file.into()),
        FileTarget::Brand => app.set_icon_draft(file.into()),
        _ if !app.get_details_open()
            || !app.get_designing()
            || app.get_selected_game().app_id != id => {}
        FileTarget::DirectExe => app.invoke_set_direct_exe(id, file.into()),
        FileTarget::Cover => app.set_custom_cover(file.into()),
        FileTarget::Banner => app.set_custom_banner(file.into()),
        FileTarget::Avatar => app.set_custom_avatar(file.into()),
        FileTarget::Logo => app.set_custom_logo(file.into()),
    }
}

pub(super) mod native {
    use super::*;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::WinitWindowAccessor;
    use std::os::windows::ffi::OsStrExt;

    pub(in crate::ui) fn owner(app: &AppWindow) -> Option<isize> {
        app.window()
            .with_winit_window(|window| match window.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
                _ => None,
            })?
    }

    // OPENFILENAMEW, commdlg.h (Win64). No hooks, custom templates or callbacks.
    #[repr(C)]
    #[derive(Default)]
    struct OpenFileName {
        size: u32,
        owner: isize,
        instance: isize,
        filter: *const u16,
        custom_filter: *mut u16,
        custom_size: u32,
        index: u32,
        file: *mut u16,
        capacity: u32,
        file_title: *mut u16,
        title_capacity: u32,
        directory: *const u16,
        title: *const u16,
        flags: u32,
        offset: u16,
        extension: u16,
        default_extension: *const u16,
        data: isize,
        hook: usize,
        template: *const u16,
        reserved: *mut std::ffi::c_void,
        reserved_size: u32,
        extra_flags: u32,
    }

    const _: () = assert!(size_of::<OpenFileName>() == 152);
    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(options: *mut OpenFileName) -> i32;
        fn CommDlgExtendedError() -> u32;
    }

    pub(super) fn choose(
        owner: isize,
        target: FileTarget,
        dir: Option<&Path>,
    ) -> Result<Option<String>, String> {
        let (title, filter) = match target {
            FileTarget::Executable => ("Добавить игру вне Steam", "Приложения (*.exe)\0*.exe\0\0"),
            FileTarget::DirectExe => (
                "Выберите EXE игры с автономным запуском",
                "Приложения (*.exe)\0*.exe\0\0",
            ),
            FileTarget::Theme => ("Импорт темы RustSteam", "Тема RustSteam (*.txt)\0*.txt\0\0"),
            _ => (
                "Выберите изображение",
                "Изображения (*.png, *.jpg, *.jpeg)\0*.png;*.jpg;*.jpeg\0\0",
            ),
        };
        let filter: Vec<_> = filter.encode_utf16().collect();
        let title: Vec<_> = title.encode_utf16().chain([0]).collect();
        let directory = dir.map(|p| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>());
        let mut file = vec![0u16; 32768];
        let mut options = OpenFileName {
            size: size_of::<OpenFileName>() as u32,
            owner,
            filter: filter.as_ptr(),
            index: 1,
            file: file.as_mut_ptr(),
            capacity: file.len() as u32,
            directory: directory
                .as_ref()
                .map_or(std::ptr::null(), |dir| dir.as_ptr()),
            title: title.as_ptr(),
            // EXPLORER | FILEMUSTEXIST | PATHMUSTEXIST | NOCHANGEDIR | HIDEREADONLY | DONTADDTORECENT
            flags: 0x80000 | 0x1000 | 0x800 | 8 | 4 | 0x02000000,
            ..Default::default()
        };
        // SAFETY: buffers stay live for this synchronous call, capacity is in
        // UTF-16 units, and all strings (including filter pairs) are terminated.
        if unsafe { GetOpenFileNameW(&mut options) } == 0 {
            // SAFETY: no arguments; read the calling thread's dialog result.
            return match unsafe { CommDlgExtendedError() } {
                0 => Ok(None),
                code => Err(format!("Не удалось выбрать файл (Windows {code:#x}).")),
            };
        }
        let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
        String::from_utf16(&file[..len])
            .map(Some)
            .map_err(|_| "Путь содержит неподдерживаемые символы.".into())
    }
}
