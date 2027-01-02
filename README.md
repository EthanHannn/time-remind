# Time Remind

**English** | [简体中文](README.zh-CN.md)

[![Latest release](https://img.shields.io/github/v/release/EthanHannn/time-remind?include_prereleases&label=release&color=38bdf8)](https://github.com/EthanHannn/time-remind/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Verified on Windows](https://img.shields.io/badge/verified-Windows%2010%2F11-0078d4)](#platform-status)

**Official site:** <https://ethanhannn.github.io/time-remind/> · [Install](#install) · [Changelog](CHANGELOG.md)

Time Remind is a lightweight, local-first desktop wellness reminder app built with Tauri 2, Vue 3, and Rust for people who spend long hours at a computer. It helps you keep a comfortable rhythm for drinking water, resting your eyes, taking short breaks, and optionally alternating sitting and standing—without breaking your flow with back-to-back popups.

## Highlights

- **Ergonomic rhythm presets & optional standing desk**: Switch between **Scientific mode** and **Focus flow mode** in one click, toggle the optional **Standing desk** reminder for sit-stand desks, or restore built-in defaults without losing stats or custom reminders.
- **Staggered scheduling** spaces out reminders with overlapping intervals. Qualifying rest and standing sessions also adjust nearby reminders.
- **9 hand-drawn companions & 3 modern palettes**: Pick from 3 Fluffy cats, 3 Cozy Shibas, and 3 Chunky mecha (ZZ Gundam, Sazabi, Nu Gundam), paired automatically or manually with **Daylight Peach**, **Aurora Indigo**, or **Cloud Porcelain** in light, dark, or system theme.
- **Flicker-free popups & live preview**: Choose **Light companion**, **System simple**, or **Illustrated companion** with smooth continuous countdown bars, one-click 5-minute snooze, collapsible timers, and an interactive **Live preview** inside Settings.
- **19 languages & local-only privacy**: Both the desktop app and Windows installer support 19 languages, with all reminders, settings, logs, and JSON backups stored strictly on your device.

## Rhythm Modes

Configure the active preset in **Settings → Reminders & sound** (switching modes updates built-in schedules while preserving history logs and custom reminders):

| Mode | Eye care | Rest break | Drink water | Standing desk (optional, off by default) |
| :--- | :--- | :--- | :--- | :--- |
| **Scientific mode** | Every 20 min · 20s look away | Every 50 min · 3 min break | Every 60 min | Every 60 min · 15 min stand |
| **Focus flow mode** | Every 30 min · 20s look away | Every 60 min · 5 min break | Every 75 min | Every 90 min · 20 min stand |

- **After a rest break** set to at least 2 minutes, enabled eye-care timers reset and the next standing reminder is set at least 15 minutes from completion. Ending early requires 20 seconds of active rest to trigger these changes.
- **After a standing session** set to at least 5 minutes, the next rest reminder is set at least 10 minutes from completion. Ending early requires 60 seconds of active standing. Eye-care timers stay unchanged.

Active time excludes screen locks and sleep. Each buffer is capped at the target reminder’s own interval. For example, if an hourly standing reminder is due in 5 minutes when a qualifying break ends, it moves to 15 minutes from now.

## Screenshots

The app and Windows installer support 19 languages with light, dark, and system themes. Built-in reminder copy follows the selected language while preserving your custom edits.

### Main window

Track countdowns for drink, eye care, rest, standing desk, and custom reminders, with quick companion switching from the status banner (shown in **Daylight Peach** Light with **Calico cat** and **Aurora Indigo** Dark with **ZZ Gundam**).

<img src="assets/screenshots/main-en.png" alt="English main window in light and dark mode, showing companion banner, drink, eye care, rest, and standing desk reminders" width="960">

### Reminder popups

Choose **Light companion**, **System simple**, or **Illustrated companion**, paired with 9 hand-drawn companions and 3 light/dark palettes. Snooze for five minutes directly, pick another saved duration, or collapse an active countdown.

<img src="assets/screenshots/popups-en.png" alt="Light companion, System simple, and Illustrated companion reminder popups across light and dark themes with Fluffy cats, Cozy Shibas, Chunky mecha, and Standing desk" width="1120">

### Settings

Organized into 3 focused tabs (**Look & companion**, **Reminders & sound**, and **System & data**), featuring the 9-character companion picker, interactive live popup preview, Scientific & Focus flow rhythm modes, optional standing desk toggle, notification sounds, Do Not Disturb schedule, and JSON backup import/export.

<img src="assets/screenshots/settings-en.png" alt="English settings showing Look & companion tab with live preview and Reminders & sound tab with rhythm presets and standing desk toggle" width="1080">

## Platform Status

| Platform | Status | Notes |
| :--- | :--- | :--- |
| **Windows** | Supported and verified | Official release target for Windows 10/11 (`x64` verified; `ARM64` preview). |
| **macOS** | Community preview, not verified | Formats and architectures vary by release. Signing, notarization, tray, autostart, lock detection, and fullscreen behavior still need real-device validation. |
| **Linux** | Community preview, not verified | Published for open-source feedback (`.deb` and `.AppImage`). Tray compatibility and desktop-environment behavior still need validation. |

Windows is the current verified release platform. macOS and Linux packages are community previews and should not be treated as fully supported until platform capability fallback and real-device validation are complete.

## Features

### Reminders & Scheduling
- Built-in **Drink water**, **Eye care**, **Rest break**, and optional **Standing desk** presets.
- **Scientific mode** and **Focus flow mode** presets, plus one-click **Restore default reminders** (preserving logs and custom reminders).
- Automatic staggered startup scheduling and cross-reminder anti-interruption coordination.
- Custom reminders with configurable name, message, interval, and optional action countdown.
- Reminder popups supporting complete, direct 5-minute snooze, custom postpone durations, skip, timeout handling, and collapsible countdown timers.

### Appearance & Companions
- **9 hand-drawn companion characters** across 3 groups:
  - **Fluffy cats**: Calico cat, Silver tabby, Scarf Siamese
  - **Cozy Shibas**: Red Shiba, Black Shiba, Cream Shiba
  - **Chunky mecha**: ZZ Gundam, Sazabi, Nu Gundam
- **3 modern color palettes** (**Daylight Peach**, **Aurora Indigo**, **Cloud Porcelain**) plus **Match character** auto-pairing, in Light, Dark, or System mode.
- **3 popup layouts** (**Light companion**, **System simple**, **Illustrated companion**) with flicker-free countdown transitions and smooth progress bars.
- Main-window companion status banner with quick character switching, plus an embedded interactive **Live preview** in Settings.

### System, Stats & Data
- Do Not Disturb schedule and Windows fullscreen detection for presentations and games.
- Start on login, silent startup in the system tray, and tray quick actions (pause/resume, quick DND).
- Daily stats, completion breakdown, trend chart, and streak tracking.
- Validated local JSON configuration export and import.
- **19-language UI and Windows installer** support.

## Install

Open the [latest GitHub release (`v0.1.17`)](https://github.com/EthanHannn/time-remind/releases/tag/v0.1.17) (or browse [all releases](https://github.com/EthanHannn/time-remind/releases)) and use the **Downloads** table at the top of the release notes to download directly for your OS and architecture:

- **Windows (Verified)**: `Time-Remind_0.1.17_windows_x64_nsis.exe` (or `arm64` preview)
- **macOS (Community preview)**: `.dmg` or `.app.zip`
- **Linux (Community preview)**: `.deb` or `.AppImage`

The Windows installer's **Startup settings** page lets you choose **Start with Windows** and, optionally, **Start silently in the system tray**. Both default off for a new installation. Silent startup only hides the window at Windows sign-in; opening the app yourself still shows it. Upgrades keep your existing choices by default, and you can change them later in **Settings → System & data**.

The Windows installer is not code-signed yet, so Windows SmartScreen may show an unknown publisher warning. macOS preview packages are not signed or notarized yet, so Gatekeeper may show a security prompt.

## Build From Source

Requirements:

- Node.js 22.13 or later (CI uses Node 24)
- pnpm 11 or later
- Rust stable
- Windows: Visual Studio Build Tools 2022
- macOS: Xcode Command Line Tools
- Linux: WebKitGTK (`4.1`), GTK 3, AppIndicator (`libayatana-appindicator3`), `librsvg`, `patchelf`, and `xdg-utils`

Common commands:

```powershell
pnpm install
pnpm lint
pnpm test
cargo test --manifest-path src-tauri/Cargo.toml
pnpm build
pnpm tauri:dev   # launches with isolated dev config (src-tauri/tauri.dev.conf.json)
```

Package commands:

```powershell
# Windows
pnpm tauri build --bundles nsis

# macOS
pnpm tauri build --bundles app,dmg

# Linux
pnpm tauri build --bundles deb,appimage
```

Expected local bundle outputs:

- Windows: `src-tauri/target/release/bundle/nsis/Time Remind_0.1.17_x64-setup.exe`
- macOS: `src-tauri/target/release/bundle/macos/Time Remind.app`, `src-tauri/target/release/bundle/dmg/Time Remind_0.1.17_*.dmg`
- Linux: `src-tauri/target/release/bundle/deb/*.deb`, `src-tauri/target/release/bundle/appimage/*.AppImage`

Only the Windows NSIS installer is currently part of the verified release flow. macOS and Linux outputs are community preview build targets.

Release rules:

- Version values in `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, release tags, and `CHANGELOG.md` must match.
- Public tags use `vMAJOR.MINOR.PATCH`, for example `v0.1.17`.
- Pull requests and release builds run [project checks](.github/workflows/checks.yml). A version tag triggers the [release workflow](.github/workflows/manual-release.yml) to build installers, generate checksums and update the download table. After a successful run, Pages rebuilds both download pages from published assets.
- Public installer names must include product name, version, platform, architecture, and package type.
- Windows remains the verified stable target; macOS and Linux outputs remain clearly marked as community preview assets until validation is complete.
- Do not replace an already published stable installer under the same tag; publish a new patch version instead.

## Data And Privacy

- All data is stored locally on your machine.
- No account is required.
- No network service is required for reminder scheduling or storage.
- Reminders, settings, statistics logs, and JSON backups are processed locally.

Use the export feature in **Settings → System & data** before reinstalling the OS or moving to another device.

## Known Limitations

- Current version is `0.1.17 Beta`.
- Windows installer is not code-signed yet.
- macOS and Linux packages are community preview assets: macOS signing/notarization is not complete, Linux tray behavior varies by desktop environment, and non-Windows lock detection, fullscreen detection, tray behavior, and autostart still need real-device validation.
- Local custom audio files and fullscreen overlay mode are not included yet.

## Official Website

The site in [`site/`](site) is plain static HTML and CSS with no build step, plus one generated data file.

```powershell
# Refresh the release snapshot, download cards, and screenshots used by the site
pnpm site:data

# Preview locally
pnpm site:preview
```

- `site/index.html` is the Chinese page, `site/en/index.html` is the English one.
- Everything between the `site:downloads` and `site:history` comment markers is generated by [`scripts/site-releases.mjs`](scripts/site-releases.mjs); edit the script instead of the generated blocks.
- Publishing: pushing a change under `site/` runs [`.github/workflows/pages.yml`](.github/workflows/pages.yml) and deploys to GitHub Pages.
- Self-hosting: [`site/Dockerfile`](site/Dockerfile) builds an Nginx image (`docker build -t time-remind-site site`) and [`site/nginx.conf`](site/nginx.conf) is ready to reuse on a normal VPS.

## Contributing

Issues and feedback are welcome. macOS and Linux support work is tracked as planned validation rather than an officially supported release.

## Changelog

See [CHANGELOG.md](CHANGELOG.md).
