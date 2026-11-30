# Time Remind

[English](README.md) | **简体中文**

[![最新版本](https://img.shields.io/github/v/release/EthanHannn/time-remind?include_prereleases&label=release&color=38bdf8)](https://github.com/EthanHannn/time-remind/releases)
[![许可证 MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Windows 已验证](https://img.shields.io/badge/verified-Windows%2010%2F11-0078d4)](#平台支持状态)

**官方网站：** <https://ethanhannn.github.io/time-remind/> · [下载安装](#安装) · [更新日志](CHANGELOG.md)

Time Remind 是一款基于 Tauri 2、Vue 3 与 Rust 构建的轻量级、本地优先桌面健康提醒工具，帮助长时间使用电脑的人保持饮水、护眼、短暂休息以及可选的站立办公节奏——并通过自动错峰与跨提醒联动，避免连环弹窗打断专注。

## 核心亮点

- **双健康节奏预设与可选站立办公**：一键切换**科学标准模式**与**办公心流模式**；支持面向升降桌用户的可选**站立办公**提醒（默认关闭），并可在不丢失历史统计与自定义提醒的前提下**恢复默认提醒**。
- **自动错峰与防打扰联动**：启动与重置时自动错开同倍周期（例如 60 分钟喝水与 20 分钟护眼）。完成休息（≥ 2 分钟）后会自动重置护眼计时，并将临近的站立提醒顺延 15 分钟；完成站立（≥ 5 分钟）后会将临近的休息提醒顺延 10 分钟。
- **9 位手绘陪伴角色与 3 套现代配色**：包含 3 位**毛绒猫咪**、3 位**软糯柴犬**和 3 位**Q版高达**（ZZ 高达、沙扎比、ν 高达），搭配**晨光杏桃**、**极光星曜**、**云境冰瓷**三套双模色板（支持**跟随角色**自动匹配，以及浅色/深色/跟随系统主题）。
- **无闪烁流畅弹窗与实时预览**：提供**轻盈陪伴**、**系统简洁**、**插画陪伴**三种布局，支持平滑连续倒计时条、一键延后 5 分钟、收起计时，以及设置页内置的交互式**实时预览**。
- **19 种语言与纯本地隐私**：应用界面与 Windows 安装向导均完整支持 19 种语言；所有提醒、设置、统计日志与备份均仅保存在本机。

## 提醒节奏模式

可在 **设置 → 提醒与声音** 中随时切换预设模式（切换后仅同步内置提醒节奏，完整保留历史打卡记录与自定义提醒）：

| 模式 | 护眼提醒 | 休息提醒 | 喝水提醒 | 站立办公（可选，默认关闭） |
| :--- | :--- | :--- | :--- | :--- |
| **科学标准模式** | 每 20 分钟 · 远眺 20 秒 | 每 50 分钟 · 休息 3 分钟 | 每 60 分钟 | 每 60 分钟 · 站立 15 分钟 |
| **办公心流模式** | 每 30 分钟 · 远眺 20 秒 | 每 60 分钟 · 休息 5 分钟 | 每 75 分钟 | 每 90 分钟 · 站立 20 分钟 |

- **休息 → 护眼与站立联动**：完成一次休息（≥ 2 分钟）后，自动重置已启用的护眼倒计时，并将 15 分钟内即将触发的站立提醒往后顺延 15 分钟。
- **站立 → 休息联动**：完成一次站立（≥ 5 分钟）后，自动将 10 分钟内即将触发的休息提醒往后顺延 10 分钟（不重置护眼）。

## 界面预览

应用与 Windows 安装向导均支持 19 种语言，以及浅色、深色和跟随系统主题。切换语言时，内置提醒文案会自动跟随，同时保留你手动编辑过的内容。

### 主界面

查看喝水、护眼、休息、站立办公与自定义提醒的倒计时，并可在顶部状态横幅一键切换陪伴角色（下图左为**晨光杏桃 · 浅色 / 暖橘三花**，右为**极光星曜 · 深色 / ZZ 高达**）。

<img src="assets/screenshots/main-zh-CN.png" alt="简体中文主界面的浅色与深色外观，展示陪伴状态横幅、喝水、护眼、休息与站立办公提醒" width="960">

### 提醒弹窗

可选择**轻盈陪伴**、**系统简洁**或**插画陪伴**，搭配 9 位手绘陪伴角色与 3 套明暗色板。支持直接稍后 5 分钟、选择其他延后时长以及收起行动倒计时。

<img src="assets/screenshots/popups-zh-CN.png" alt="轻盈陪伴、系统简洁和插画陪伴三种弹窗在浅色与深色下的效果，展示毛绒猫咪、软糯柴犬、Q版高达与站立办公" width="1120">

### 设置页

采用三标签结构（**外观与角色**、**提醒与声音**、**系统与数据**），包含 9 位陪伴角色选择、交互式弹窗实时预览、科学标准/办公心流模式切换、站立办公开关、提醒声音、免打扰时段以及 JSON 配置导入导出。

<img src="assets/screenshots/settings-zh-CN.png" alt="简体中文设置页，左为外观与角色及实时预览，右为提醒节奏模式、站立办公、声音与免打扰设置" width="1080">

## 平台支持状态

| 平台 | 当前状态 | 说明 |
| :--- | :--- | :--- |
| **Windows** | 已支持 / 已验证 | 当前正式发布目标，支持 Windows 10/11（`x64` 已验证；`ARM64` 预览）。 |
| **macOS** | 社区预览，未验证 | 随发布提供 `.dmg` 与 `.app.zip` 预览包用于开源反馈；签名、公证、托盘、自启动、锁屏和全屏行为仍需实机验证。 |
| **Linux** | 社区预览，未验证 | 随发布提供 `.deb` 与 `.AppImage` 预览包用于开源反馈；托盘兼容性与不同桌面环境差异仍需验证。 |

Windows 是当前已验证发布平台。macOS 和 Linux 安装包属于社区预览，在完成平台能力降级与实机验证前，不视为完整支持。

## 主要功能

### 提醒与智能调度
- 内置**喝水提醒**、**护眼提醒**、**休息提醒**，以及面向升降桌的可选**站立办公**预设。
- 支持**科学标准模式**与**办公心流模式**切换，并提供**恢复默认提醒**（不删历史统计与自定义提醒）。
- 自动错峰调度与跨提醒防打扰联动，减少同点撞车与连续弹窗。
- 自定义提醒名称、文案、间隔及可选行动倒计时。
- 提醒弹窗支持完成、一键稍后 5 分钟、自定义延后时长、跳过、超时处理及收起计时。

### 外观与陪伴角色
- **9 位手绘陪伴角色**，分属 3 组：
  - **毛绒猫咪**：暖橘三花、银渐层英短、围巾暹罗
  - **软糯柴犬**：经典赤柴、青海波黑柴、奶油白柴
  - **Q版高达**：ZZ 高达、沙扎比、ν 高达
- **3 套现代明暗配色**（**晨光杏桃**、**极光星曜**、**云境冰瓷**）与**跟随角色**自动配色，兼容亮色、暗色和跟随系统主题。
- **3 种弹窗布局**（**轻盈陪伴**、**系统简洁**、**插画陪伴**），切入倒计时无闪烁跳动，进度条连续平滑刷新。
- 主界面顶部陪伴状态横幅支持快捷换角，设置页内置交互式**实时预览**与**桌面弹出**测试。

### 系统集成、统计与数据
- 免打扰时段，以及 Windows 演示或游戏真全屏时自动延后提醒。
- 开机自启动、托盘静默启动与系统托盘快捷菜单（暂停/恢复、快速免打扰）。
- 今日统计、完成分布环图、历史趋势图与连续打卡记录。
- 带校验的本地 JSON 配置导出与导入。
- 应用界面与 Windows 安装向导完整支持 **19 种语言**。

## 安装

前往 [最新 GitHub Release（`v0.1.14`）](https://github.com/EthanHannn/time-remind/releases/tag/v0.1.14)（或查看 [全部版本](https://github.com/EthanHannn/time-remind/releases)），直接在发布说明顶部的 **Downloads** 表格中按系统和架构点击下载：

- **Windows（已验证）**：`Time-Remind_0.1.14_windows_x64_nsis.exe`（另提供 `arm64` 预览包）
- **macOS（社区预览）**：`.dmg` 或 `.app.zip`
- **Linux（社区预览）**：`.deb` 或 `.AppImage`

Windows 安装向导提供**启动设置**页：可选择**开机启动**，勾选后再选择**静默启动，仅驻留系统托盘**。新安装默认不勾选；静默启动只在开机自启时隐藏主窗口，手动打开应用仍会显示主界面。升级默认保留原有选择，后续也可在 **设置 → 系统与数据** 中修改。

当前 Windows 安装包未做代码签名，SmartScreen 可能提示未知发布者；macOS 预览包暂未签名和公证，可能出现 Gatekeeper 安全提示。

## 从源码构建

环境要求：

- Node.js 22.13 或更高版本（CI 使用 Node 24）
- pnpm 11 或更高版本
- Rust stable
- Windows：Visual Studio Build Tools 2022
- macOS：Xcode Command Line Tools
- Linux：WebKitGTK（`4.1`）、GTK 3、AppIndicator（`libayatana-appindicator3`）、`librsvg`、`patchelf` 及 `xdg-utils`

常用命令：

```powershell
pnpm install
pnpm lint
pnpm test
cargo test --manifest-path src-tauri/Cargo.toml
pnpm build
pnpm tauri:dev   # 使用独立开发配置（src-tauri/tauri.dev.conf.json）启动
```

平台打包命令：

```powershell
# Windows
pnpm tauri build --bundles nsis

# macOS
pnpm tauri build --bundles app,dmg

# Linux
pnpm tauri build --bundles deb,appimage
```

本地构建预期产物：

- Windows：`src-tauri/target/release/bundle/nsis/Time Remind_0.1.14_x64-setup.exe`
- macOS：`src-tauri/target/release/bundle/macos/Time Remind.app`、`src-tauri/target/release/bundle/dmg/Time Remind_0.1.14_*.dmg`
- Linux：`src-tauri/target/release/bundle/deb/*.deb`、`src-tauri/target/release/bundle/appimage/*.AppImage`

当前只有 Windows NSIS 安装包属于已验证发布流程，macOS 和 Linux 产物属于社区预览构建目标。

发布规则：

- `package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml`、发布标签和 `CHANGELOG.md` 中的版本号必须一致。
- 公开发布标签使用 `vMAJOR.MINOR.PATCH`，例如 `v0.1.14`。
- 推送 `v*` 标签到 GitHub 会自动运行 [`.github/workflows/manual-release.yml`](.github/workflows/manual-release.yml)，完成跨平台构建、生成 `SHA256SUMS.txt`，并通过 [`scripts/release-downloads-table.mjs`](scripts/release-downloads-table.mjs) 在 Release 正文顶部自动写入直链下载表格。
- 对外安装包名称必须包含产品名、版本号、平台、架构和安装包类型。
- Windows 仍是已验证 stable 目标；macOS 和 Linux 产物在验证完成前保持标注为社区预览资产。
- 不要在同一个正式标签下替换已发布安装包；如需修复，发布新的 PATCH 版本。

## 数据与隐私

- 所有数据保存在本机。
- 不需要账号。
- 提醒调度与数据存储不依赖网络服务。
- 提醒、设置、统计日志和 JSON 导入导出均在本地处理。

建议在重装系统或迁移设备前使用 **设置 → 系统与数据** 中的导出功能备份配置。

## 已知限制

- 当前版本为 `0.1.14 Beta`。
- Windows 安装包暂未进行代码签名。
- macOS 与 Linux 安装包属于社区预览资产：macOS 签名与公证尚未完成，Linux 托盘行为会受桌面环境影响，非 Windows 平台的锁屏检测、全屏检测、托盘行为和开机自启动仍需实机验证。
- 本地自定义音频提示音、全屏遮罩模式尚未完成。

## 官方网站

[`site/`](site) 目录是纯静态 HTML 与 CSS，无需构建，只有一个自动生成的数据文件。

```powershell
# 刷新站点使用的发布快照、下载卡片和截图
pnpm site:data

# 本地预览
pnpm site:preview
```

- `site/index.html` 是中文首页，`site/en/index.html` 是英文首页。
- `site:downloads` 与 `site:history` 注释标记之间的内容由 [`scripts/site-releases.mjs`](scripts/site-releases.mjs) 生成，请修改脚本而不是直接编辑生成块。
- 发布：推送 `site/` 下的改动会触发 [`.github/workflows/pages.yml`](.github/workflows/pages.yml)，自动部署到 GitHub Pages。
- 自建托管：[`site/Dockerfile`](site/Dockerfile) 可构建 Nginx 镜像（`docker build -t time-remind-site site`），[`site/nginx.conf`](site/nginx.conf) 也能直接用在普通 VPS 上。

## 参与反馈

欢迎提交 Issue 与建议。macOS 和 Linux 支持当前按计划验证推进，尚不属于正式发布范围。

## 变更记录

见 [CHANGELOG.md](CHANGELOG.md)。
