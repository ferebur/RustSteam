//! Draft colors, installed font selection and portable theme files.
//! File transfers and system font enumeration run off the event loop.
use super::{fonts, lock_games, path_text, AppWindow, Edit, SharedLibrary};
use ruststeam::profile::ThemePreset;
use ruststeam::theme::{hex, CustomTheme};
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::path::{Path, PathBuf};

fn rgb(color: Color) -> u32 {
    u32::from_be_bytes([0, color.red(), color.green(), color.blue()])
}

fn color(rgb: Option<u32>) -> Color {
    rgb.map_or_else(Color::default, |v| {
        let [_, r, g, b] = v.to_be_bytes();
        Color::from_rgb_u8(r, g, b)
    })
}

pub(super) fn custom(app: &AppWindow) -> CustomTheme {
    let selected = |value: Color| (value.alpha() != 0).then(|| rgb(value));
    CustomTheme {
        family: app.get_custom_family().to_string(),
        canvas: selected(app.get_custom_canvas()),
        accent: selected(app.get_custom_accent()),
    }
}

fn match_family(app: &AppWindow) {
    let active = app.get_custom_family();
    let choices = app.get_theme_families();
    let found = choices
        .iter()
        .position(|name| name.eq_ignore_ascii_case(&active));
    let available = active.is_empty() || found.is_some();
    app.set_family_available(available);
    if app.get_theme_editor() {
        app.set_draft_font(found.map_or_else(|| app.get_font_index(), |i| i as i32));
    }
    app.set_font_warning(if !available && choices.row_count() > 0 {
        format!("Шрифт «{active}» недоступен. Используется резервный шрифт.").into()
    } else {
        Default::default()
    });
}

fn install_choices(app: &AppWindow, names: Vec<String>) {
    let mut choices: Vec<_> = app.get_basic_fonts().iter().collect();
    let basic = choices.len();
    for name in names {
        if !choices[..basic]
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&name))
        {
            choices.push(SharedString::from(name));
        }
    }
    app.set_theme_families(ModelRc::new(VecModel::from(choices)));
    app.set_fonts_busy(false);
    match_family(app);
}

fn load_fonts(app: &AppWindow) {
    match_family(app);
    if app.get_theme_families().row_count() != 0 || app.get_fonts_busy() {
        return;
    }
    app.set_fonts_busy(true);
    let weak = app.as_weak();
    let worker = std::thread::Builder::new()
        .name("installed-fonts".into())
        .spawn(move || {
            let names = fonts::list();
            let _ = weak.upgrade_in_event_loop(move |app| install_choices(&app, names));
        });
    if worker.is_err() {
        install_choices(app, Vec::new());
        app.set_font_warning("Не удалось прочитать список шрифтов Windows.".into());
    }
}

pub(super) fn apply(app: &AppWindow, preset: ThemePreset) {
    app.set_accent_index(preset.accent.into());
    app.set_palette_index(preset.palette.into());
    app.set_font_index(preset.style.font.into());
    app.set_background_index(preset.style.background.into());
    app.set_spacing_index(preset.style.spacing.into());
    app.set_density_index(preset.style.density.into());
    app.set_custom_accent(color(preset.custom.accent));
    app.set_custom_canvas(color(preset.custom.canvas));
    app.set_custom_family(preset.custom.family.into());
    if !app.get_custom_family().is_empty() {
        load_fonts(app);
    } else {
        match_family(app);
    }
}

fn preview(app: &AppWindow) -> bool {
    let accent = app.get_draft_accent();
    let canvas = app.get_draft_canvas();
    match CustomTheme::from_fields("", accent.trim(), canvas.trim()) {
        Ok(CustomTheme {
            accent: Some(accent),
            canvas: Some(canvas),
            ..
        }) => {
            app.set_sample_accent(color(Some(accent)));
            app.set_sample_canvas(color(Some(canvas)));
            app.set_draft_error(Default::default());
            true
        }
        result => {
            app.set_draft_error(
                result
                    .err()
                    .unwrap_or("Заполните оба цвета. Например, #83E2C5.")
                    .into(),
            );
            false
        }
    }
}

fn save_draft(app: &AppWindow) {
    if !app.get_editable() || !app.get_theme_editor() || app.get_fonts_busy() || !preview(app) {
        return;
    }
    let index = app.get_draft_font() as usize;
    let Some(family) = app.get_theme_families().row_data(index) else {
        return;
    };
    if index < app.get_basic_fonts().row_count() {
        app.set_font_index(index as i32);
        app.set_custom_family(Default::default());
    } else {
        app.set_font_index(0);
        app.set_custom_family(family);
    }
    app.set_family_available(true);
    app.set_font_warning(Default::default());
    app.invoke_use_colors(app.get_sample_accent(), app.get_sample_canvas());
    app.set_theme_editor(false);
    app.invoke_edit(Edit::Preferences, 0, Default::default());
    app.set_theme_message("Тема применена. Экспорт создаст отдельный файл.".into());
}

pub(super) fn wire(app: &AppWindow, library: &SharedLibrary, path: PathBuf) {
    let weak = app.as_weak();
    app.on_open_theme(move || {
        let Some(app) = weak.upgrade() else { return };
        if !app.get_editable() || app.get_theme_busy() {
            return;
        }
        app.set_draft_accent(hex(rgb(app.get_active_accent())).into());
        app.set_draft_canvas(hex(rgb(app.get_active_canvas())).into());
        app.set_theme_editor(true);
        preview(&app);
        load_fonts(&app);
    });
    let weak = app.as_weak();
    app.on_preview_theme(move || {
        if let Some(app) = weak.upgrade() {
            preview(&app);
        }
    });
    let weak = app.as_weak();
    app.on_save_theme(move || {
        if let Some(app) = weak.upgrade() {
            save_draft(&app);
        }
    });

    let weak = app.as_weak();
    let shared = library.clone();
    app.on_transfer_theme(move |exporting, selected| {
        let Some(app) = weak.upgrade() else { return };
        if !app.get_editable() || app.get_theme_busy() || app.get_theme_editor() {
            return;
        }
        let (preset, active) = {
            let data = lock_games(&shared);
            (
                data.profile.preset(),
                data.profile_file.clone().unwrap_or_else(|| path.clone()),
            )
        };
        let alternative = if exporting && active == path {
            ruststeam::data::profile_alternative(&path)
        } else {
            None
        };
        let path = if exporting {
            active.with_file_name("theme.txt")
        } else {
            if selected.is_empty() {
                return;
            }
            PathBuf::from(selected.as_str())
        };
        let weak = app.as_weak();
        app.set_theme_busy(true);
        app.set_theme_message("Работа с файлом…".into());
        let task = std::thread::Builder::new()
            .name("theme".into())
            .spawn(move || {
                let transfer = |file: &Path| {
                    if exporting {
                        preset.export_next(file).map(|dest| (dest, None))
                    } else {
                        ThemePreset::import(file).map(|value| (file.to_owned(), Some(value)))
                    }
                };
                let mut result = transfer(&path);
                if let (Some(alt), Err(e)) = (alternative, &result) {
                    if e.kind() == std::io::ErrorKind::PermissionDenied {
                        result = transfer(&alt.join("theme.txt"));
                    }
                }
                let _ = weak.upgrade_in_event_loop(move |app| {
                    app.set_theme_busy(false);
                    if let Ok((file, _)) = &result {
                        app.set_theme_location(path_text(Some(file)));
                    }
                    let message = match result {
                        Ok((_, Some(theme))) if app.get_editable() => {
                            apply(&app, theme);
                            app.invoke_edit(Edit::Preferences, 0, Default::default());
                            "Тема применена."
                        }
                        Ok((_, Some(_))) => "Профиль недоступен для записи.",
                        Ok((_, None)) => {
                            "Тема сохранена. Файл можно перенести на другой компьютер."
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                            "Нет свободного имени для экспорта темы."
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            "Выбранный файл темы не найден."
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                            "Файл темы повреждён или версия не поддерживается."
                        }
                        Err(_) => "Ошибка доступа к файлу темы.",
                    };
                    app.set_theme_message(message.into());
                });
            });
        if task.is_err() {
            app.set_theme_busy(false);
            app.set_theme_message("Не удалось запустить обработку темы.".into());
        }
    });
}
