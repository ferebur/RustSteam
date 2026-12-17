=== ТЗ: этап 4, часть 1 — список установленных игр ===

Контекст: готовы src/steam/library.rs (parse_library_folders, ParseError, токенизатор VDF) и src/steam/discovery.rs (discover_libraries, discover_library_folders). Их логику не меняй.

Сделать:
1. Новый модуль src/steam/manifest.rs, объяви его в src/steam.rs (pub mod manifest;).
2. Структура InstalledGame { app_id: u32, name: String, install_dir: String, size_on_disk: u64, last_played: Option<u64>, library: PathBuf }. Derive: Debug, Clone, PartialEq.
3. Чистая функция parse_app_manifest(acf: &str) -> Result<AppManifest, ParseError>. Читает файл appmanifest_*.acf (корневой ключ "AppState"): поля appid, name, installdir, SizeOnDisk, LastPlayed, StateFlags. Остальное игнорируй. Обязательные: appid, name, installdir (иначе ParseError::InvalidEntry). Числа в манифесте строками: парсь аккуратно, без паники. Полностью установленной считай игру, у которой StateFlags & 4 != 0.
4. Переиспользуй токенизатор из library.rs: единственная разрешённая правка там — повысить видимость до pub(crate). Логику не меняй, свой токенизатор не пиши.
5. Функция scan_installed_games(libraries: &[PathBuf]) -> Vec<InstalledGame>: для каждой библиотеки читает steamapps\appmanifest_*.acf, пропускает нечитаемые и битые файлы (не падает целиком), оставляет только полностью установленные (StateFlags & 4). Сортирует по name без учёта регистра. Дедуплицирует по app_id.
6. Без новых зависимостей. Без unwrap/expect вне тестов. Для временных папок в тестах — std::env::temp_dir.

Тесты — ровно 3:
- parse_app_manifest разбирает типичный манифест (все поля);
- parse_app_manifest отвергает манифест без name (InvalidEntry);
- scan_installed_games на временной библиотеке: две установленные игры (сортировка по имени), одна недоустановленная (StateFlags без бита 4) и один битый файл — результат только две игры.

Ограничения: не трогай UI и src/main.rs, GUI не запускай; без обложек, сети и запуска игр; маленький diff.

Проверки по порядку: cargo fmt --check → cargo clippy --all-targets (без warnings) → cargo test → cargo build. Не говори «готово», пока все четыре не прошли.

Отчёт: изменённые файлы, публичные сигнатуры, принятые решения, результаты проверок, известные минусы. Код целиком не вставляй.
