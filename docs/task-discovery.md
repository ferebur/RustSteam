=== ТЗ: этап 3, часть 2 — обнаружение библиотек Steam ===

Контекст: парсер parse_library_folders уже готов в src/steam/library.rs. Его логику не меняй.

Сделать:
1. Новый модуль src/steam/discovery.rs, объяви его в src/steam.rs (pub mod discovery;).
2. Поиск пути установки Steam, по порядку:
   - реестр HKCU\Software\Valve\Steam, значение SteamPath;
   - реестр HKLM\SOFTWARE\WOW6432Node\Valve\Steam, значение InstallPath;
   - C:\Program Files (x86)\Steam.
   Возвращай первый путь, который существует на диске. Если не найден, верни Ok(None) или ошибку (твой выбор, опиши в отчёте).
3. Функция discover_library_folders() -> Result<Vec<PathBuf>, DiscoveryError>:
   - читает <steam>\steamapps\libraryfolders.vdf;
   - вызывает parse_library_folders;
   - добавляет папку самого Steam, если её нет в списке;
   - убирает дубликаты (без учёта регистра и конечного слеша);
   - оставляет только существующие директории.
4. Чистая часть принимает корень Steam параметром и не трогает реестр. Реестр — тонкая обёртка под #[cfg(windows)].
5. Единственная новая зависимость — winreg. Версию проверь через cargo search / cargo add --dry-run, features минимальные. В отчёте объясни, зачем она нужна. Dev-зависимости не добавляй (для временных папок в тестах — std::env::temp_dir).
6. DiscoveryError: Display + std::error::Error, без unwrap/expect вне тестов.

Тесты — ровно 3, только чистая часть, без реального реестра и Steam:
- две библиотеки в libraryfolders.vdf → оба пути в результате;
- дубликат и несуществующий путь → отфильтрованы;
- нет libraryfolders.vdf → поведение из п.2, зафиксируй в тесте.

Ограничения: не трогай UI и src/main.rs, GUI не запускай; без сканирования игр (appmanifest) и сети; маленький diff.

Проверки по порядку: cargo fmt --check → cargo clippy (без warnings) → cargo test → cargo build. Не говори «готово», пока все четыре не прошли.

Отчёт: изменённые файлы, сигнатуры публичных функций, решение по п.2, версия winreg и почему, результаты проверок, известные минусы. Код целиком в отчёт не вставляй.