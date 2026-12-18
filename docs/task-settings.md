=== ТЗ: этап 7 — раздел Settings (override пути Steam) ===

Контекст: готовы Library UI (список игр, поиск, запуск через steam://) и Downloads UI; discovery находит Steam через реестр/каталог по умолчанию. Нужно дать пользователю ручной override пути Steam без новых зависимостей — мини-файл key=value в `%APPDATA%\RustSteam\settings.ini`.

Сделать:
1. Новый модуль src/settings.rs, объявить в src/lib.rs (pub mod settings;). Settings { steam_path: Option<PathBuf> } (Debug/Default/Clone/PartialEq/Eq); load/save по пути; load: отсутствующий файл = defaults, комментарии `#` и неизвестные ключи игнорируются, пустое значение steam_path = None; save: пересоздаёт файл, создаёт родительские каталоги; looks_like_steam_root(path) — существующая директория с подпапкой steamapps; default_path() — `%APPDATA%\RustSteam\settings.ini`.
2. src/steam/discovery.rs: вариант ошибки DiscoveryError::OverrideInvalid { path }; resolve_steam_root(Option<&Path>) — Some+директория → Ok(путь как есть, реестр не читается), Some+нет → OverrideInvalid, None → find_steam_root/SteamNotFound; discover_library_folders_with(Option<&Path>); старую discover_library_folders() удалить (единственный вызывающий — UI), examples/discover.rs перевести на *_with(None).
3. UI (ui/app.slint): свойства steam_path_text (поле), steam_root_text (текущий root), settings_hint; колбэки steam_apply_requested(string), steam_reset_requested; секция Settings — заголовок «Каталог Steam», текст текущего root, LineEdit + SmallButton «Применить»/«Сбросить», пояснение, settings_hint оранжевым (#c47a5a) как status_hint.
4. src/ui/mod.rs: путь settings-файла с fallback на temp-директорию при отсутствии APPDATA; Settings::load при старте (ошибка = defaults + hint); общий Arc<Mutex<Option<PathBuf>>> для override (хелпер lock_override по образцу lock_games); refresh_library/refresh_downloads получают снимок override и работают через resolve_steam_root/discover_library_folders_with/discover_libraries; refresh_library ставит steam_root_text и после успеха триггерит refresh_downloads; «Применить» — trim, валидация looks_like_steam_root, save, обновление override, перескан; «Сбросить» — save defaults, очистка поля и override, перескан; все сканы в фоновых потоках, результат через invoke_from_event_loop.
5. Без новых зависимостей. Без unsafe. Без unwrap/expect вне тестов.

Тесты:
- settings.rs: roundtrip override; отсутствующий файл = defaults; комментарии/неизвестные ключи игнорируются; пустое значение и reset очищают override; save создаёт родительские каталоги; валидация root (steamapps есть/нет, файл).
- discovery.rs: override-директория используется как есть; невалидный override → OverrideInvalid (#[cfg(windows)]).

Ограничения: не трогать downloads/launch/manifest/library; GUI не запускать.

Проверки по порядку: cargo fmt --check → cargo clippy --all-targets (без warnings) → cargo test → cargo build. Не говори «готово», пока все четыре не прошли.

Отчёт: изменённые файлы, публичные сигнатуры, принятые решения, результаты проверок, известные минусы. Код целиком не вставляй.