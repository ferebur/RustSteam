<div align="center">
  <img src="assets/ruststeam.png" width="112" alt="Значок RustSteam">
  <h1>RustSteam</h1>
  <p><strong>Русский</strong> · <a href="README.en.md">English</a> · <a href="README.zh-CN.md">简体中文</a></p>
  <p><strong>Легковесный альтернативный клиент для управления библиотекой Steam и запуска игр в Windows 11</strong></p>
  <p>
    <img alt="Windows 11 x64" src="https://img.shields.io/badge/Windows_11-x64-1677D2?style=flat-square">
    <img alt="Rust" src="https://img.shields.io/badge/Rust-2021-B84F28?style=flat-square">
    <img alt="Slint" src="https://img.shields.io/badge/Slint-1.19-7451C8?style=flat-square">
    <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/License-MIT-16866B?style=flat-square"></a>
  </p>
  <p>
    <a href="#start">Быстрый старт</a> ·
    <a href="docs/LIBRARY.md">Руководство</a> ·
    <a href="docs/roadmap.md">Планы</a> ·
    <a href="https://github.com/ferebur/RustSteam/issues">Сообщить об ошибке</a>
  </p>
  <p><strong>Основной разработчик:</strong> <a href="https://github.com/ferebur">Ferebur</a><br>Разработка, тестирование и документация при помощи ИИ: <a href="https://github.com/codex">OpenAI Codex</a> и ChatGPT.</p>
</div>

RustSteam — легковесный альтернативный клиент для управления библиотекой Steam и запуска игр. Он собирает установленные игры с разных дисков в одном окне. Найдите игру по нескольким буквам, оставьте заметку о том, где остановились, или закрепите на главной коллекцию для следующего кооперативного вечера.

> **Попробуйте с клавиатуры.** Нажмите <kbd>Ctrl</kbd> + <kbd>F</kbd> и начните вводить название. Когда останется одна игра, нажмите <kbd>Ctrl</kbd> + <kbd>Enter</kbd>, чтобы запустить её через Steam.

## Что внутри

| Раздел | Что можно сделать |
| :--- | :--- |
| **Главная** | Расставить пять блоков в удобном порядке, скрыть лишние и выбрать стартовый экран. |
| **Библиотека** | Переключаться между списком и сеткой обложек, добавлять игры в избранное и собирать коллекции. |
| **Карточка игры** | Записать цель на следующую сессию, открыть папку установки или перейти в Steam. |
| **Загрузки** | Проверить, сколько осталось скачать и какие обновления ждут в очереди. |
| **Хранилище** | Узнать, сколько места занимают игры на каждом диске. |

**Играете с дивана?** В режиме «Диван» карточки становятся крупнее. На геймпаде XInput выберите игру крестовиной, нажмите <kbd>A</kbd> для просмотра карточки и ещё раз для запуска. Кнопка <kbd>B</kbd> возвращает назад. Управление на физическом геймпаде ещё проверяется.

<a id="start"></a>

## Быстрый старт

Для сборки под Windows 11 x64 понадобятся [Git](https://git-scm.com/), [Rust с Cargo](https://rustup.rs/) и инструменты сборки MSVC с Windows SDK. Установите официальный [клиент Steam](https://store.steampowered.com/about/) и откройте PowerShell.

```powershell
git clone https://github.com/ferebur/RustSteam.git
cd RustSteam
cargo build --release --locked
.\target\release\ruststeam.exe
```

При первом запуске RustSteam ищет библиотеки по данным Steam. Если игры с другого диска не появились, укажите путь к библиотеке в настройках, например `D:\SteamLibrary`, и нажмите <kbd>F5</kbd>.

### Первые действия

| Клавиши | Действие |
| :--- | :--- |
| <kbd>Ctrl</kbd> + <kbd>K</kbd> | Найти игру или раздел. Попробуйте ввести «загрузки». |
| <kbd>Enter</kbd> | Открыть карточку выбранной игры. |
| <kbd>F5</kbd> | Обновить текущий раздел и перечитать обложки в библиотеке. |

## Как RustSteam работает со Steam

RustSteam читает локальные манифесты и берёт обложки из кэша Steam. Запуск игры передаётся официальному клиенту через `steam://run/<app_id>`. Установкой, авторизацией и очередью обновлений управляет Steam.

Коллекции, заметки и оформление хранятся в `%APPDATA%\RustSteam\profile.txt`. Они общие для текущего пользователя Windows и не синхронизируются с аккаунтом Steam. Для встроенного веб-чата используется WebView2.

Подробности о [реализованных функциях и проверках](docs/STATUS.md) и [замерах производительности](docs/performance-2026-12-23.md) доступны в документации.

## Лицензия

Код RustSteam распространяется по [лицензии MIT](LICENSE). У сторонних библиотек и игровых материалов свои лицензии. RustSteam — независимый проект, не связанный с Valve.
