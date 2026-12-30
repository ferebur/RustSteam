//! One pending game action at a time. Approval applies to the displayed
//! target only and is consumed exactly once, including on errors.

use super::{launch_game, lock_games, AppWindow, LocalGame, Sender, SharedLibrary, WriteRequest};
use crate::ui::GamePrompt;
use ruststeam::steam::exit::{GameProcess, GameWindow};
use slint::ComponentHandle;

pub(super) enum Request {
    Play(u32),
    Exit(u32),
    Answer(bool),
}

enum Action {
    Play(u32, Option<LocalGame>),
    Exit(u32, GameProcess, GameWindow),
}

#[derive(Default)]
pub(super) struct Gate {
    pending: Option<Action>,
}

pub(super) fn wire(app: &AppWindow, queue: Sender<WriteRequest>) {
    let weak = app.as_weak();
    let submit = move |request| {
        let Some(app) = weak.upgrade() else { return };
        if app.get_game_action_busy() != matches!(request, Request::Answer(_)) {
            return;
        }
        app.set_game_action_busy(true);
        if queue.send(WriteRequest::Game(request)).is_err() {
            app.set_game_action_busy(false);
            app.set_status_hint("Не удалось передать запрос.".into());
        }
    };
    let play = submit.clone();
    let exit = submit.clone();
    app.on_game_clicked(move |id| play(Request::Play(id as u32)));
    app.on_close_game(move |id| exit(Request::Exit(id as u32)));
    app.on_answer_game(move |yes| submit(Request::Answer(yes)));
}

impl Gate {
    pub(super) fn handle(
        &mut self,
        request: Request,
        shared: &SharedLibrary,
        ui: &slint::Weak<AppWindow>,
        dirty: &mut bool,
    ) {
        let result = self.execute(request, shared, ui, dirty);
        if let Err(error) = &result {
            ruststeam::log::log_error(error);
        }
        let _ = ui.upgrade_in_event_loop(move |app| {
            match result {
                Ok(Some(prompt)) => {
                    app.set_game_prompt(prompt);
                    return;
                }
                Err(error) => app.set_status_hint(error.into()),
                Ok(None) => {}
            }
            app.set_game_action_busy(false);
        });
    }

    fn execute(
        &mut self,
        request: Request,
        shared: &SharedLibrary,
        ui: &slint::Weak<AppWindow>,
        dirty: &mut bool,
    ) -> Result<Option<GamePrompt>, String> {
        let action = match request {
            Request::Play(id) => {
                let catalog = lock_games(shared);
                let target = catalog.launch_target(id)?.cloned();
                if let Some(prompt) = launch_prompt(
                    &catalog.game(id).ok_or("Игра больше недоступна.")?.name,
                    catalog.local(id).is_some(),
                    target.as_ref(),
                ) {
                    self.pending = Some(Action::Play(id, target));
                    return Ok(Some(prompt));
                }
                Action::Play(id, target)
            }
            Request::Exit(id) => {
                let (name, process) = {
                    let catalog = lock_games(shared);
                    let game = catalog.game(id).ok_or("Игра больше недоступна.")?;
                    (game.name.clone(), catalog.close_target(id)?)
                };
                let window = process.window()?;
                let prompt = GamePrompt {
                    question: "Выйти из игры?".into(),
                    game: name.into(),
                    explanation: format!(
                        "Сохраните прогресс. Окно {} получит обычный запрос на закрытие.",
                        window.executable
                    )
                    .into(),
                    confirm: "Выйти из игры".into(),
                };
                self.pending = Some(Action::Exit(id, process, window));
                return Ok(Some(prompt));
            }
            Request::Answer(yes) => {
                let Some(action) = self.pending.take().filter(|_| yes) else {
                    return Ok(None);
                };
                action
            }
        };
        match action {
            Action::Play(id, target) => launch_game(shared, ui, id, target, dirty)?,
            Action::Exit(id, process, window) => {
                if lock_games(shared).close_target(id)? != process {
                    return Err("Игра или её окно изменились. Повторите запрос.".into());
                }
                process.request_exit(&window)?;
                let _ = ui.upgrade_in_event_loop(|app| {
                    app.set_status_hint("Запрос на выход отправлен. Проверьте окно игры.".into());
                });
            }
        }
        Ok(None)
    }
}

fn launch_prompt(name: &str, local: bool, target: Option<&LocalGame>) -> Option<GamePrompt> {
    let (explanation, confirm) = match target {
        None => ("Для запуска игры нужен Steam. Если клиент закрыт, он откроется.", "Открыть Steam"),
        Some(exe) if !local || exe.path.split(['/', '\\']).any(|part| {
            part.eq_ignore_ascii_case("steamapps") || part.eq_ignore_ascii_case("steam.exe")
        }) => (
            "RustSteam запустит выбранный EXE напрямую. Если игре требуется Steam, она может открыть его сама.",
            "Запустить EXE",
        ),
        Some(_) => return None,
    };
    Some(GamePrompt {
        question: "Открывать Steam?".into(),
        game: name.into(),
        explanation: explanation.into(),
        confirm: confirm.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_and_possible_steam_handoffs_ask_but_standalone_exes_do_not() {
        let mut exe = LocalGame {
            path: r"D:\Games\Example.exe".into(),
            last_played: 0,
            size_on_disk: 0,
        };
        assert!(launch_prompt("Example", true, Some(&exe)).is_none());
        assert!(launch_prompt("Example", false, Some(&exe)).is_some());
        assert!(launch_prompt("Example", false, None).is_some());
        for path in [
            r"C:\Steam\STEAM.exe",
            r"D:\SteamApps\common\Example\Example.exe",
        ] {
            exe.path = path.into();
            assert!(launch_prompt("Example", true, Some(&exe)).is_some());
        }
    }
}
