<div align="center">
  <img src="assets/ruststeam.png" width="112" alt="RustSteam 图标">
  <h1>RustSteam</h1>
  <p><a href="README.md">Русский</a> · <a href="README.en.md">English</a> · <strong>简体中文</strong></p>
  <p><strong>适用于 Windows 11 的轻量级替代客户端，可管理 Steam 游戏库并启动游戏</strong></p>
  <p>
    <img alt="Windows 11 x64" src="https://img.shields.io/badge/Windows_11-x64-1677D2?style=flat-square">
    <img alt="Rust" src="https://img.shields.io/badge/Rust-2021-B84F28?style=flat-square">
    <img alt="Slint" src="https://img.shields.io/badge/Slint-1.19-7451C8?style=flat-square">
    <a href="LICENSE"><img alt="MIT 许可证" src="https://img.shields.io/badge/License-MIT-16866B?style=flat-square"></a>
  </p>
  <p>
    <a href="#start">快速开始</a> ·
    <a href="docs/LIBRARY.md">使用指南（俄语）</a> ·
    <a href="docs/roadmap.md">路线图（俄语）</a> ·
    <a href="https://github.com/ferebur/RustSteam/issues">报告问题</a>
  </p>
  <p><strong>主要开发者：</strong><a href="https://github.com/ferebur">Ferebur</a><br>由 OpenAI Codex 和 ChatGPT 提供 AI 辅助开发、测试及文档编写。</p>
</div>

RustSteam 是一款轻量级替代客户端，用于管理 Steam 游戏库和启动游戏。它将不同磁盘上已安装的游戏集中在一个窗口中。只需输入几个字母即可找到游戏，记录上次玩到了哪里，或者将一个收藏合集固定到主页，为下一次联机游戏做好准备。

> **试试键盘操作。** 按 <kbd>Ctrl</kbd> + <kbd>F</kbd> 并开始输入游戏名称。当只剩一个游戏时，按 <kbd>Ctrl</kbd> + <kbd>Enter</kbd> 即可通过 Steam 启动它。

## 功能一览

| 区域 | 可执行的操作 |
| :--- | :--- |
| **主页** | 按自己的习惯排列五个模块，隐藏不需要的模块，并选择启动页面。 |
| **游戏库** | 在列表和封面网格之间切换，将游戏添加到收藏，并创建合集。 |
| **游戏详情** | 记录下次游戏的目标，打开安装文件夹，或跳转到 Steam。 |
| **下载** | 查看剩余下载量，以及哪些更新正在排队。 |
| **存储** | 查看游戏在各磁盘上占用多少空间。 |

**喜欢坐在沙发上玩游戏？** “沙发”模式会放大游戏卡片。使用 XInput 手柄的方向键选中游戏，按 <kbd>A</kbd> 查看详情，再按一次即可启动游戏。按 <kbd>B</kbd> 返回。实体手柄上的操作仍在测试中。

<a id="start"></a>

## 快速开始

要在 Windows 11 x64 上构建程序，需要安装 [Git](https://git-scm.com/)、[Rust 和 Cargo](https://rustup.rs/)，以及带有 Windows SDK 的 MSVC 构建工具。安装官方 [Steam 客户端](https://store.steampowered.com/about/)，然后打开 PowerShell。

```powershell
git clone https://github.com/ferebur/RustSteam.git
cd RustSteam
cargo build --release --locked
.\target\release\ruststeam.exe
```

首次启动时，RustSteam 会根据 Steam 的数据查找游戏库。如果其他磁盘上的游戏没有显示，请在设置中指定游戏库路径（例如 `D:\SteamLibrary`），然后按 <kbd>F5</kbd>。

### 常用操作

| 按键 | 操作 |
| :--- | :--- |
| <kbd>Ctrl</kbd> + <kbd>K</kbd> | 查找游戏或功能区域。可以试着输入“загрузки”（下载）。 |
| <kbd>Enter</kbd> | 打开所选游戏的详情。 |
| <kbd>F5</kbd> | 刷新当前区域并重新读取游戏库中的封面。 |

## RustSteam 如何与 Steam 协作

RustSteam 读取本地清单文件，并从 Steam 缓存中获取游戏封面。游戏启动请求通过 `steam://run/<app_id>` 交由官方客户端处理。游戏安装、身份验证和更新队列仍由 Steam 管理。

合集、笔记和外观设置保存在 `%APPDATA%\RustSteam\profile.txt` 中。这些数据由当前 Windows 用户共用，不会与 Steam 账号同步。设置底部的“实验性功能”中，Steam 好友和液态玻璃效果默认关闭。启用 Steam 好友后，可以使用 SteamID64 和个人 API 密钥，通过官方 Steam Web API 手动获取好友列表。密钥不会保存，关闭该功能时也不需要密钥。RustSteam 不支持收发聊天消息。

如需了解[已实现的功能和测试情况](docs/STATUS.md)以及[性能测试结果](docs/performance-2026-12-23.md)，请参阅项目文档（俄语）。

## 许可证

RustSteam 代码依据 [MIT 许可证](LICENSE) 发布。第三方库和游戏素材各自适用其许可证。RustSteam 是独立项目，与 Valve 无关联。
