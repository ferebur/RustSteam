=== ТЗ: этап 5 — запуск игр через steam:// ===

Контекст: готовы Library UI (список игр, поиск) и логика discovery/manifest. Официальный интерфейс запуска — протокол `steam://run/<app_id>`, зарегистрированный самим Steam.

Сделать:
1. Новый модуль src/steam/launch.rs, объявить в src/steam.rs (pub mod launch;).
2. run_url(app_id: u32) -> Result<String, LaunchError>: собирает `steam://run/<app_id>`, app id 0 отвергает (InvalidAppId).
3. LaunchError { InvalidAppId(u32), Open(String) } с Display и Error.
4. launch_with(app_id, open): инъекция функции «открыть URL» — вся логика тестируется без ОС.
5. #[cfg(windows)] launch(app_id): диспатч URL в системный обработчик (cmd /c start "" <url>) — fire-and-forget, без блокировки UI-потока.
6. UI: клик по GameRow → callback game_clicked(int) → launch; ошибка показывается строкой status_hint под списком, курсор на строке — Pointer.
7. Без новых зависимостей. Без unsafe. Без unwrap/expect вне тестов.

Тесты (в launch.rs):
- run_url собирает URL и отвергает 0;
- launch_with передаёт URL в инъекцию, не зовёт её при InvalidAppId, пробрасывает ошибку опенера как Open;
- launch(0) на Windows отвергает id без спавна процесса.

Ограничения: не трогать discovery/manifest/library; GUI не запускать.

Проверки по порядку: cargo fmt --check → cargo clippy --all-targets (без warnings) → cargo test → cargo build. Не говори «готово», пока все четыре не прошли.

Отчёт: изменённые файлы, публичные сигнатуры, принятые решения, результаты проверок, известные минусы. Код целиком не вставляй.