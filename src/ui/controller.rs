//! Poll only for an active controller session. Losing focus drops the sender,
//! waking the worker immediately even during a slow disconnected-device scan.

use super::{AppWindow, PadAction};
use ruststeam::controller::{Action, Controller};
use slint::winit_030::winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use slint::winit_030::{winit::event::WindowEvent, EventResult, WinitWindowAccessor};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::sync::{mpsc, Arc};
use std::time::Duration;

pub(super) fn wire(app: &AppWindow) {
    let weak = app.as_weak();
    let mut modifiers = ModifiersState::empty();
    app.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::Focused(focused) => {
                modifiers = ModifiersState::empty();
                if let Some(app) = weak.upgrade() {
                    app.set_window_focused(*focused);
                }
            }
            WindowEvent::ModifiersChanged(state) => modifiers = state.state(),
            // The physical shortcut survives layout changes and controls that
            // consume the text event. Only handle the foreground window.
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state.is_pressed() && palette_shortcut(modifiers, event.physical_key) => {
                if let Some(app) = weak.upgrade() {
                    if !event.repeat {
                        app.invoke_toggle_palette();
                    }
                    return EventResult::PreventDefault;
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });

    let weak = app.as_weak();
    let session = RefCell::new(None);
    app.on_controller_toggled(move |enabled| {
        // A new session starts with a fresh baseline, even on a quick Alt+Tab.
        session.take();
        if !enabled {
            return;
        }
        let (stop, receiver) = mpsc::channel::<()>();
        let stop = Arc::new(stop);
        let alive = Arc::downgrade(&stop);
        let ui = weak.clone();
        let result = std::thread::Builder::new()
            .name("controller".into())
            .spawn(move || {
                let mut controller = Controller::default();
                while alive.strong_count() > 0 {
                    if let Some(action) = controller.poll() {
                        let current = alive.clone();
                        if ui
                            .upgrade_in_event_loop(move |app| {
                                if current.strong_count() > 0 && app.get_controller_active() {
                                    app.invoke_controller_input(map_action(action));
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    let delay = if controller.is_connected() {
                        Duration::from_millis(33)
                    } else {
                        Duration::from_secs(2)
                    };
                    if receiver.recv_timeout(delay) != Err(mpsc::RecvTimeoutError::Timeout) {
                        break;
                    }
                }
            });
        match result {
            Ok(_) => session.replace(Some(stop)),
            Err(error) => {
                if let Some(app) = weak.upgrade() {
                    app.set_status_hint(format!("Геймпад недоступен: {error}").into());
                }
                None
            }
        };
    });
}

fn palette_shortcut(modifiers: ModifiersState, key: PhysicalKey) -> bool {
    modifiers == ModifiersState::CONTROL && key == PhysicalKey::Code(KeyCode::KeyK)
}

#[test]
fn command_shortcut_uses_the_physical_key_and_does_not_steal_altgr() {
    let k = PhysicalKey::Code(KeyCode::KeyK);
    assert!(palette_shortcut(ModifiersState::CONTROL, k));
    assert!(!palette_shortcut(ModifiersState::empty(), k));
    assert!(!palette_shortcut(
        ModifiersState::CONTROL | ModifiersState::ALT,
        k
    ));
    assert!(!palette_shortcut(
        ModifiersState::CONTROL,
        PhysicalKey::Code(KeyCode::KeyF)
    ));
}

fn map_action(action: Action) -> PadAction {
    match action {
        Action::Up => PadAction::Up,
        Action::Down => PadAction::Down,
        Action::Left => PadAction::Left,
        Action::Right => PadAction::Right,
        Action::Accept => PadAction::Confirm,
        Action::Back => PadAction::Back,
        Action::NextView => PadAction::NextView,
    }
}
