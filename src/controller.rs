//! Foreground gamepad navigation. The caller owns the polling lifetime.

use std::time::{Duration, Instant};

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const REPEAT_INTERVAL: Duration = Duration::from_millis(110);

/// One navigation command per poll, independent of the input device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    Accept,
    Back,
    NextView,
}

impl Action {
    fn priority(self) -> u8 {
        match self {
            Self::Back => 3,
            Self::NextView => 2,
            Self::Accept => 1,
            Self::Up | Self::Down | Self::Left | Self::Right => 0,
        }
    }
}

/// Tracks all four XInput slots without starting a thread or timer.
#[derive(Debug, Default)]
pub struct Controller {
    slots: [Slot; 4],
    last_scan: Option<Instant>,
}

impl Controller {
    /// Call only while the UI is accepting controller input.
    pub fn poll(&mut self) -> Option<Action> {
        self.poll_with(Instant::now(), read_gamepad)
    }

    /// Whether a fast polling interval is useful after the most recent poll.
    pub fn is_connected(&self) -> bool {
        self.slots.iter().any(|slot| slot.buttons.is_some())
    }

    /// Forget all input on focus loss so held buttons cannot launch a game on return.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn poll_with(
        &mut self,
        now: Instant,
        mut read: impl FnMut(u32) -> Option<Gamepad>,
    ) -> Option<Action> {
        let scan = self
            .last_scan
            .is_none_or(|last| now.duration_since(last) >= SCAN_INTERVAL);
        if scan {
            self.last_scan = Some(now);
        }
        let mut action: Option<Action> = None;
        // Consume every slot's edges even if another pad already sent a command.
        for (index, slot) in (0..).zip(&mut self.slots) {
            if !scan && slot.buttons.is_none() {
                continue;
            }
            let Some(pad) = read(index) else {
                *slot = Slot::default();
                continue;
            };
            if let Some(next) = slot.update(now, pad) {
                // Buttons win over held sticks and cancellation wins over launching.
                if action.is_none_or(|current| next.priority() > current.priority()) {
                    action = Some(next);
                }
            }
        }
        action
    }
}

#[derive(Debug, Default)]
struct Slot {
    buttons: Option<u16>,
    direction: Option<Action>,
    repeat_at: Option<Instant>,
}

impl Slot {
    fn update(&mut self, now: Instant, pad: Gamepad) -> Option<Action> {
        const A: u16 = 0x1000;
        const B: u16 = 0x2000;
        const Y: u16 = 0x8000;
        let direction = pad.direction(self.direction);
        let changed = self.direction != direction;
        self.direction = direction;
        // The first sample after a (re)connect establishes a baseline only.
        let pressed = pad.buttons & !self.buttons.replace(pad.buttons)?;
        if pad.buttons & (A | B | Y) != 0 {
            self.repeat_at = None;
            if pressed & B != 0 {
                return Some(Action::Back);
            }
            // Never interpret a button chord as a request to launch.
            return match pad.buttons & (A | B | Y) {
                Y if pressed & Y != 0 => Some(Action::NextView),
                A if pressed & A != 0 => Some(Action::Accept),
                _ => None,
            };
        }
        let direction = direction?;
        if changed {
            self.repeat_at = Some(now + REPEAT_DELAY);
        } else if self.repeat_at.is_some_and(|due| now >= due) {
            self.repeat_at = Some(now + REPEAT_INTERVAL);
        } else {
            return None;
        }
        Some(direction)
    }
}

// Field order and widths match XINPUT_GAMEPAD in the Windows SDK's Xinput.h.
#[derive(Default)]
#[repr(C)]
struct Gamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    left_x: i16,
    left_y: i16,
    right_x: i16,
    right_y: i16,
}

impl Gamepad {
    fn direction(&self, held: Option<Action>) -> Option<Action> {
        match self.buttons & 0x000f {
            1 | 5 | 9 => return Some(Action::Up),
            2 | 6 | 10 => return Some(Action::Down),
            4 => return Some(Action::Left),
            8 => return Some(Action::Right),
            0 => (),
            _ => return None,
        }
        // Prefer the previous axis near a diagonal. A smaller release threshold
        // prevents analog noise from creating repeated first presses.
        let x = i32::from(self.left_x);
        let y = i32::from(self.left_y);
        let horizontal = if x < 0 { Action::Left } else { Action::Right };
        let vertical = if y < 0 { Action::Down } else { Action::Up };
        let strength =
            |axis: i32, action| axis.abs() + if held == Some(action) { 4_000 } else { 0 };
        let dx = strength(x, horizontal);
        let dy = strength(y, vertical);
        (dx.max(dy) >= 16_000).then_some(if dx > dy { horizontal } else { vertical })
    }
}

#[cfg(windows)]
fn read_gamepad(index: u32) -> Option<Gamepad> {
    #[repr(C)]
    #[derive(Default)]
    struct State {
        packet: u32,
        pad: Gamepad,
    }
    const _: () = assert!(std::mem::size_of::<State>() == 16);

    // SAFETY: WINAPI uses the system ABI, DWORD is u32, and State matches XINPUT_STATE.
    #[link(name = "Xinput")]
    unsafe extern "system" {
        unsafe fn XInputGetState(index: u32, state: *mut State) -> u32;
    }
    let mut state = State::default();
    // SAFETY: poll_with passes indices 0..4 and a unique, aligned, writable State
    // lives for the whole call. XInput does not retain its output pointer.
    let result = unsafe { XInputGetState(index, &mut state) };
    // A disconnected device or read failure invalidates the slot until the next scan.
    (result == 0).then_some(state.pad)
}

#[cfg(not(windows))]
fn read_gamepad(_: u32) -> Option<Gamepad> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buttons(buttons: u16) -> Gamepad {
        Gamepad {
            buttons,
            ..Default::default()
        }
    }

    #[test]
    fn commands_require_a_fresh_press_after_connect_or_focus_change() {
        for (button, action) in [
            (0x1000, Action::Accept),
            (0x2000, Action::Back),
            (0x8000, Action::NextView),
        ] {
            let mut input = Controller::default();
            let now = Instant::now();
            let poll = |input: &mut Controller, mask| {
                input.poll_with(now, |i| (i == 2).then(|| buttons(mask)))
            };
            assert_eq!(poll(&mut input, button), None);
            assert!(input.is_connected());
            assert_eq!(poll(&mut input, 0), None);
            assert_eq!(poll(&mut input, button), Some(action));
            assert_eq!(poll(&mut input, button), None);
            input.reset();
            assert!(!input.is_connected());
            assert_eq!(poll(&mut input, button), None);
            assert_eq!(poll(&mut input, button), None);
        }
    }

    #[test]
    fn disconnected_slots_are_throttled_and_reconnect_with_a_new_baseline() {
        let mut input = Controller::default();
        let now = Instant::now();
        input.poll_with(now, |i| (i == 3).then(Gamepad::default));
        input.poll_with(now, |i| {
            assert_eq!(i, 3);
            None
        });
        assert!(!input.is_connected());
        input.poll_with(now + Duration::from_secs(1), |_| {
            panic!("empty slot probed")
        });
        let later = now + Duration::from_secs(2);
        assert_eq!(input.poll_with(later, |_| Some(buttons(0x1000))), None);
        assert!(input.is_connected());
        input.poll_with(later, |_| Some(buttons(0)));
        let press = |i| Some(buttons(if i == 0 { 4 } else { 0x1000 }));
        assert_eq!(input.poll_with(later, press), Some(Action::Accept));
        assert_eq!(input.poll_with(later, press), None);
    }

    #[test]
    fn cancel_wins_over_launch_and_releasing_a_chord_does_not_confirm() {
        let mut input = Controller::default();
        let now = Instant::now();
        let mut sample = |a, b| input.poll_with(now, |i| Some(buttons(if i == 0 { a } else { b })));
        assert_eq!(sample(0, 0), None);
        assert_eq!(sample(0x2000, 0x1000), Some(Action::Back));
        assert_eq!(sample(0, 0x1000), None);
        assert_eq!(sample(0x2000, 0), Some(Action::Back));
        assert_eq!(sample(0x3000, 0), None);
        assert_eq!(sample(0x1000, 0), None);
        assert_eq!(sample(0, 0), None);
        assert_eq!(sample(0x1000, 0), Some(Action::Accept));
    }

    #[test]
    fn dpad_repeats_only_after_delay_and_never_catches_up_a_backlog() {
        let mut slot = Slot::default();
        let now = Instant::now();
        let mut sample = |ms, mask| slot.update(now + Duration::from_millis(ms), buttons(mask));
        assert_eq!(sample(0, 0), None);
        assert_eq!(sample(1, 1), Some(Action::Up));
        assert_eq!(sample(350, 1), None);
        assert_eq!(sample(351, 1), Some(Action::Up));
        assert_eq!(sample(352, 1), None);
        assert_eq!(sample(2000, 1), Some(Action::Up));
        assert_eq!(sample(2001, 1), None);
        assert_eq!(sample(2002, 2), Some(Action::Down));
        assert_eq!(sample(2003, 4), Some(Action::Left));
        assert_eq!(sample(2004, 8), Some(Action::Right));
        assert_eq!(sample(2005, 0), None);
    }

    #[test]
    fn stick_ignores_drift_and_diagonal_jitter_and_handles_full_negative_range() {
        let mut slot = Slot::default();
        let now = Instant::now();
        let mut sample = |left_x, left_y| {
            slot.update(
                now,
                Gamepad {
                    left_x,
                    left_y,
                    ..Default::default()
                },
            )
        };
        assert_eq!(sample(0, 0), None);
        assert_eq!(sample(9000, 9000), None);
        assert_eq!(sample(18000, 0), Some(Action::Right));
        assert_eq!(sample(15000, 0), None);
        assert_eq!(sample(20000, 21000), None);
        assert_eq!(sample(0, i16::MIN), Some(Action::Down));
        assert_eq!(sample(i16::MIN, 0), Some(Action::Left));
        assert_eq!(sample(0, i16::MAX), Some(Action::Up));
    }
}
