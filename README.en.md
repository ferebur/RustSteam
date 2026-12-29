<div align="center">
  <img src="assets/ruststeam.png" width="112" alt="RustSteam icon">
  <h1>RustSteam</h1>
  <p><a href="README.md">Русский</a> · <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a></p>
  <p><strong>A lightweight alternative client for managing your Steam library and launching games on Windows 11</strong></p>
  <p>
    <img alt="Windows 11 x64" src="https://img.shields.io/badge/Windows_11-x64-1677D2?style=flat-square">
    <img alt="Rust" src="https://img.shields.io/badge/Rust-2021-B84F28?style=flat-square">
    <img alt="Slint" src="https://img.shields.io/badge/Slint-1.19-7451C8?style=flat-square">
    <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/License-MIT-16866B?style=flat-square"></a>
  </p>
  <p>
    <a href="#start">Quick start</a> ·
    <a href="docs/LIBRARY.md">User guide (Russian)</a> ·
    <a href="docs/roadmap.md">Roadmap (Russian)</a> ·
    <a href="https://github.com/ferebur/RustSteam/issues">Report a bug</a>
  </p>
  <p><strong>Lead developer:</strong> <a href="https://github.com/ferebur">Ferebur</a><br>AI-assisted development, testing, and documentation with OpenAI Codex and ChatGPT.</p>
</div>

RustSteam is a lightweight alternative client for managing your Steam library and launching games. It brings games installed on different drives together in one window. Find a game with just a few letters, leave a note about where you left off, or pin a collection to your home screen for the next co-op evening.

> **Try it with your keyboard.** Press <kbd>Ctrl</kbd> + <kbd>F</kbd> and start typing the title. When only one game remains, press <kbd>Ctrl</kbd> + <kbd>Enter</kbd> to launch it through Steam.

## What's inside

| Section | What you can do |
| :--- | :--- |
| **Home** | Arrange five blocks in a convenient order, hide the ones you do not need, and choose the startup screen. |
| **Library** | Switch between a list and a cover grid, add games to favorites, and create collections. |
| **Game details** | Write down your goal for the next session, open the installation folder, or go to Steam. |
| **Downloads** | Check how much is left to download and which updates are queued. |
| **Storage** | See how much space games take up on each drive. |

**Playing from the couch?** Couch mode makes game tiles larger. On an XInput gamepad, select a game with the D-pad, press <kbd>A</kbd> to open its details, then press it again to launch. Press <kbd>B</kbd> to go back. Controls on a physical gamepad are still being tested.

<a id="start"></a>

## Quick start

To build for Windows 11 x64, you will need [Git](https://git-scm.com/), [Rust with Cargo](https://rustup.rs/), and the MSVC build tools with the Windows SDK. Install the official [Steam client](https://store.steampowered.com/about/) and open PowerShell.

```powershell
git clone https://github.com/ferebur/RustSteam.git
cd RustSteam
cargo build --release --locked
.\target\release\ruststeam.exe
```

On its first launch, RustSteam discovers libraries using Steam's data. If games on another drive do not appear, specify your library path in settings, for example `D:\SteamLibrary`, and press <kbd>F5</kbd>.

### First steps

| Keys | Action |
| :--- | :--- |
| <kbd>Ctrl</kbd> + <kbd>K</kbd> | Find a game or a section. Try typing “загрузки” (Downloads). |
| <kbd>Enter</kbd> | Open the details for the selected game. |
| <kbd>F5</kbd> | Refresh the current section and reload covers in the library. |

## How RustSteam works with Steam

RustSteam reads local manifests and retrieves covers from Steam's cache. Game launches are handed off to the official client through `steam://run/<app_id>`. Steam manages installation, authentication, and the update queue.

Collections, notes, and appearance settings are stored in `%APPDATA%\RustSteam\profile.txt`. They are shared by the current Windows user and do not sync with a Steam account. Steam Friends and Liquid Glass are off by default under Experimental features at the bottom of Settings. If enabled, Steam Friends can fetch the list on request through the official Steam Web API using your SteamID64 and personal API key. The key is not saved or required when the feature is off. Messaging is not supported.

Details about [implemented features and checks](docs/STATUS.md) and [performance measurements](docs/performance-2026-12-23.md) are available in the documentation (Russian).

## License

RustSteam's code is distributed under the [MIT License](LICENSE). Third-party libraries and game assets have their own licenses. RustSteam is an independent project and is not affiliated with Valve.
