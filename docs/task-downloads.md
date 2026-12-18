=== ТЗ: этап 6 — раздел Downloads ===

Контекст: готовы Library UI (список игр, поиск, запуск через steam://) и логика discovery/manifest. Единственный файловый сигнал об активной загрузке без подключения к запущенному Steam — папки `<library>\steamapps\downloading\<app_id>\`; их размер = уже полученные байты (общий размер загрузки из ФС неизвестен).

Сделать:
1. Новый модуль src/steam/downloads.rs, объявить в src/steam.rs (pub mod downloads;).
2. ActiveDownload { app_id: u32, library: PathBuf, downloaded_bytes: u64 } (Debug/Clone/PartialEq).
3. scan_active_downloads(libraries: &[PathBuf]) -> Vec<ActiveDownload>: для каждой библиотеки читает `steamapps\downloading\*`; папки с числовым именем — активные загрузки; нечисловые имена, файлы и нечитаемые папки пропускаются; дедуп по app_id (первое вхождение), сортировка по app_id; рекурсивный подсчёт размера папки.
4. UI (ui/app.slint): компонент DownloadRow (имя + строка «<app_id> · загружено <size>», без интерактива — загрузки управляет Steam), SmallButton («Обновить»), свойства download_entries/downloads_hint, callback downloads_refresh_requested; поиск в шапке виден только в секции Library.
5. src/ui/mod.rs: refresh_downloads(app: &Weak<AppWindow>, all_games) — фоновый поток discovery → scan → invoke_from_event_loop; имена игр разрешаются по списку установленных (find_game_name), fallback «Игра <app_id>»; первый скан запускается после результата скана библиотек, далее — по кнопке; ошибки discovery показываются в downloads_hint.
6. Без новых зависимостей. Без unsafe. Без unwrap/expect вне тестов.

Тесты:
- downloads.rs: скан находит папки, суммирует размеры по подпапкам, пропускает мусор, сортирует; отсутствующая папка downloading → пустой результат.
- ui/mod.rs: to_download_entry формирует отображение (имя, app_id, «1 MB», библиотека); find_game_name берёт имя из списка установленных и откатывается к «Игра <app_id>».

Ограничения: прогресс/скорость загрузки не реализуются (требовали бы разбора недocumented-логов Steam — нельзя); не трогать discovery/manifest/launch/library; GUI не запускать.

Проверки по порядку: cargo fmt --check → cargo clippy --all-targets (без warnings) → cargo test → cargo build. Не говори «готово», пока все четыре не прошли.

Отчёт: изменённые файлы, публичные сигнатуры, принятые решения, результаты проверок, известные минусы. Код целиком не вставляй.