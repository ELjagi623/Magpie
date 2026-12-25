<div align="center">

<img src="docs/images/icon.png" alt="Magpie icon" width="96">

# Magpie

**Camera card offload with verified copies, plus fast culling. For Windows.**

[Download](https://github.com/ELjagi623/Magpie/releases/latest) · [Features](#features) · [Getting started](#getting-started) · [Build from source](#build-from-source)

**English** · [简体中文](README.zh-CN.md)

</div>

Magpie copies a memory card into a dated project folder, verifies every file, and tells you which files you already have. Then you can rate and cull them in the same window. Everything runs locally.

![Backup comparison and copy setup](docs/images/copy.png)

## Features

### Offload

- **Card detection** for common camera layouts (DCIM, Sony XAVC and XDCAM, AVCHD, Canon Cinema), or add a drive or folder by hand
- **Verified copies**: each destination file is read back from disk and compared by hash (BLAKE3 by default)
- **Backup comparison**: new, already backed up, deleted while culling, or copied before but no longer found
- **Copy by shooting date**, and into several projects at once when a card holds more than one shoot
- **Pause, resume or cancel**. Cancel removes only what that job wrote. An interrupted copy can be resumed
- **Never overwrites** an existing file, and only reads from the card while copying

![A paused copy](docs/images/copying.png)

### Folder structure

Put everything in one folder (the default), keep the card's folders, or draw your own template: connect file types to folders in a node editor. With more than one camera, files are sorted by camera using their capture info.

![Folder structure editor](docs/images/folder-structure.png)

### Cull

- Grid, list and loupe views, with full-screen preview
- Star ratings, color labels and filters by type, camera, date, lens and more
- Sync marks between RAW and JPEG pairs
- Focus check for possibly soft photos (experimental)
- Deleted photos go to the Recycle Bin

![Culling view](docs/images/cull.png)

<sub>The photos in these screenshots are computer-generated demo images.</sub>

## Getting started

You need Windows 10 or 11 (64-bit).

1. Download `Magpie_<version>_x64-setup.exe` from the [latest release](https://github.com/ELjagi623/Magpie/releases/latest) and run it.
2. On first launch, choose where your footage should be stored.
3. Insert a card, enter a project name and select **Start copying**.
4. When verification passes, clear the card from the same screen, or switch to **Cull**.

> [!NOTE]
> The installer is not code signed. If Windows shows "Windows protected your PC", choose **More info → Run anyway**. The interface uses WebView2, which is included in Windows 11; the installer downloads it if it is missing.

> [!WARNING]
> Magpie is an early release. Quick format has not been tested on a real memory card, and pause, cancel and card removal during a copy have not been verified on real hardware. Try it with a card you can afford to lose, and confirm your backup before clearing one.

## How your files are handled

| Situation | What happens |
| --- | --- |
| A file with the same name already exists | Identical content is skipped; different content gets a suffix |
| Verification fails for a file | It is listed, and you can copy it again |
| Clearing a card | You choose between deleting media files and a quick format; files without a confirmed backup are counted and need an extra confirmation |
| Project folders | Contain your media, plus XMP sidecars for RAW files you rate. Settings, records and manifests are kept in your user profile |

## Build from source

Prerequisites: the latest stable [Rust](https://rustup.rs/) with the MSVC build tools, and WebView2.

```powershell
git clone https://github.com/ELjagi623/Magpie.git
cd Magpie
cargo install tauri-cli --version "^2" --locked
cargo tauri build
```

The installer is written to `target\release\bundle\nsis\`. Use `cargo tauri dev` to run a development build, and `cargo test --workspace` to run the tests.

| Path | Contents |
| --- | --- |
| `crates/core` | Detection, copying, verification, backup comparison, culling, card clearing |
| `crates/platform` | Windows drive APIs, and a mock used by tests |
| `crates/cli` | Command-line front end |
| `app/src-tauri` | [Tauri 2](https://tauri.app/) shell |
| `app/ui` | Plain HTML, CSS and JavaScript interface |
