//! Steam Chat is a child of the main window, clipped to the Friends drawer.

use crate::ui::{AppWindow, ChatBounds};
use ruststeam::steam::launch::{chat_navigation_allowed, CHAT_URL};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use wry::dpi::{PhysicalPosition, PhysicalSize};

const KEEP_ALIVE: Duration = Duration::from_secs(30);

struct Chat {
    view: wry::WebView,
    _context: wry::WebContext,
}

fn bounds(area: ChatBounds) -> wry::Rect {
    wry::Rect {
        position: PhysicalPosition::new(area.left, area.top).into(),
        size: PhysicalSize::new(area.width.max(1) as u32, area.height.max(1) as u32).into(),
    }
}

pub(crate) fn wire(app: &AppWindow) {
    let external = app.as_weak();
    app.on_browser_chat(move || {
        if let Some(app) = external.upgrade() {
            crate::ui::dispatch(&app, || {
                ruststeam::steam::launch::open_chat_page().map_err(|e| e.to_string())?;
                Ok("Чат открыт в браузере.")
            });
        }
    });
    let chat = Rc::new(RefCell::new(None::<Chat>));
    let weak = app.as_weak();
    let current = Rc::clone(&chat);
    app.on_chat_resized(move || {
        let Some(app) = weak.upgrade() else { return };
        let result = current
            .borrow()
            .as_ref()
            .map(|chat| chat.view.set_bounds(bounds(app.get_chat_bounds())));
        if let Some(Err(err)) = result {
            current.take();
            app.set_friends_hint(
                format!("Не удалось изменить размер чата: {err}. Откройте панель заново.").into(),
            );
        }
    });

    let weak = app.as_weak();
    let unload = Timer::default();
    app.on_chat_requested(move || {
        let Some(app) = weak.upgrade() else { return };
        unload.stop();
        if !app.get_friends_open() {
            let Some(current) = chat.take() else { return };
            // Return keyboard input to the host before hiding the native child.
            if let Err(err) = current.view.focus_parent() {
                app.set_friends_hint(format!("Не удалось вернуть фокус: {err}").into());
            }
            if let Err(err) = current.view.set_visible(false) {
                app.set_friends_hint(format!("Не удалось скрыть чат: {err}").into());
                return;
            }
            chat.replace(Some(current));
            let cached = Rc::clone(&chat);
            unload.start(TimerMode::SingleShot, KEEP_ALIVE, move || {
                cached.take();
            });
            return;
        }
        if let Some(current) = chat.take() {
            // A hidden drawer may have moved to another monitor or been resized.
            let restored = current
                .view
                .set_bounds(bounds(app.get_chat_bounds()))
                .and_then(|()| current.view.set_visible(true));
            if restored.is_ok() {
                chat.replace(Some(current));
                return;
            }
            // Recreate a stale native view below.
        }
        app.set_friends_hint("Открываем чат Steam…".into());
        let current = Rc::clone(&chat);
        let handle = weak.clone();
        if let Err(err) = slint::spawn_local(async move {
            let Some(app) = handle.upgrade() else { return };
            // The native parent may not exist yet for a --friends startup.
            let native = app.window().winit_window().await;
            if !app.get_friends_open() || current.borrow().is_some() {
                return;
            }
            let result = native
                .map_err(|err| err.to_string())
                .and_then(|window| open_chat(&window, &app));
            if !app.get_friends_open() {
                return;
            }
            match result {
                Ok(opened) => {
                    current.replace(Some(opened));
                    app.invoke_chat_resized();
                }
                Err(err) => app.set_friends_hint(
                    format!("Не удалось открыть чат Steam. Нажмите «В браузере». {err}").into(),
                ),
            }
        }) {
            app.set_friends_hint(format!("Не удалось открыть чат: {err}").into());
        }
    });
}

fn open_chat(
    parent: &slint::winit_030::winit::window::Window,
    app: &AppWindow,
) -> Result<Chat, String> {
    let local = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .ok_or("LOCALAPPDATA is missing")?;
    let profile = std::path::PathBuf::from(local)
        .join("RustSteam")
        .join("SteamChat");
    match build_chat(parent, app, profile, false) {
        Ok(view) => Ok(view),
        Err(first) => {
            let Some(dir) = ruststeam::data::private_alternative() else {
                return Err(first);
            };
            // Do not reuse or copy a locked WebView profile. The isolated
            // session deliberately does not persist sign-in across restarts.
            build_chat(parent, app, dir.join("ChatPrivate"), true)
                .map_err(|second| format!("{first} • {second}"))
        }
    }
}

fn build_chat(
    parent: &slint::winit_030::winit::window::Window,
    app: &AppWindow,
    profile: std::path::PathBuf,
    private: bool,
) -> Result<Chat, String> {
    let mut context = wry::WebContext::new(Some(profile));
    let close = app.as_weak();
    let loaded = app.as_weak();
    let view = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_incognito(private)
        .with_url(CHAT_URL)
        .with_navigation_handler(|url| chat_navigation_allowed(&url))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        // The native child receives its own keyboard events. Only a fixed
        // close action crosses the boundary, never the contents of a field.
        .with_initialization_script(
            r#"if (window === window.top) {
                window.addEventListener("keydown", event => {
                    if (event.isTrusted && event.key === "Escape" && !event.isComposing) {
                        window.ipc.postMessage("close-friends");
                    }
                }, true);
            }"#,
        )
        .with_ipc_handler(move |request| {
            if request.body() == "close-friends"
                && chat_navigation_allowed(&request.uri().to_string())
            {
                let _ = close.upgrade_in_event_loop(|app| app.set_friends_open(false));
            }
        })
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, wry::PageLoadEvent::Finished) {
                // Navigation can finish after the slide-in or a DPI change.
                let _ = loaded.upgrade_in_event_loop(|app| {
                    if app.get_friends_open() {
                        app.invoke_chat_resized();
                    }
                });
            }
        })
        .with_background_color((25, 27, 36, 255))
        .with_bounds(bounds(app.get_chat_bounds()))
        .build_as_child(parent)
        .map_err(|err| format!("WebView2: {err}"))?;
    Ok(Chat {
        view,
        _context: context,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_is_positioned_in_the_right_drawer_at_150_percent() {
        let area = bounds(ChatBounds {
            left: 1020,
            top: 195,
            width: 570,
            height: 840,
        });
        assert_eq!(area.position, PhysicalPosition::new(1020, 195).into());
        assert_eq!(area.size, PhysicalSize::new(570u32, 840).into());
    }

    #[test]
    fn minimized_chat_never_passes_negative_dimensions_to_windows() {
        let area = bounds(ChatBounds {
            width: 0,
            height: -130,
            ..Default::default()
        });
        assert_eq!(area.size, PhysicalSize::new(1u32, 1).into());
    }
}
