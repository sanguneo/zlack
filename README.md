<p align="center">
  <img src="docs/og.png" width="640" alt="Zlack">
</p>

# Zlack

<img src="src-tauri/icons/128x128.png" width="64" align="right" alt="Zlack icon">

Zlack is an unofficial Slack desktop client. It's built with Tauri, so it runs Slack in your system's webview instead of a bundled browser.

[![Release](https://img.shields.io/github/v/release/sanguneo/zlack?color=36C5F0)](https://github.com/sanguneo/zlack/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-ECB22E)](LICENSE)

[한국어](README.ko.md)

## Install

Download the file for your system from the [latest release](https://github.com/sanguneo/zlack/releases/latest).

| System | File |
| --- | --- |
| Windows (x64) | `Zlack_<version>_x64-setup.exe` or `Zlack_<version>_x64_en-US.msi` |
| macOS 10.13 or later (Intel and Apple Silicon) | `Zlack_<version>_universal.dmg` |
| Linux (x86_64) | `Zlack_<version>_amd64.deb`, `Zlack-<version>-1.x86_64.rpm`, or `Zlack_<version>_amd64.AppImage` |

Once installed, Zlack checks the same release page for updates.

## What it does

- Signs in to more than one workspace, each in its own window. The two most recently used stay loaded; the others reload when you switch back. Press `Ctrl+1` to `Ctrl+9` to switch between them.
- Shows Slack messages as native system notifications. On Windows and macOS, clicking one opens its conversation.
- Puts an icon in the system tray that shows unread and mention state. Closing the window hides it to the tray instead of quitting.
- Opens `slack://` links, including `slack://open?team=...` and `slack://channel?team=...&id=...`.
- Sends Google sign-in to your default browser, because Google blocks sign-in inside embedded webviews.
- Asks before saving an image or attachment, and never overwrites an existing file in Downloads.
- Remembers whether the window was maximized.

## Custom CSS

Put a file named `zlack.css` in the same folder as the Zlack executable. Zlack loads it into Slack on start, so you can restyle anything the page shows.

## Build from source

You'll need Node.js 18 or later, Rust, and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for your system.

```sh
npm install
npm run tauri build
```

`npm run tauri dev` starts a development build, and `npm test` runs the JavaScript tests. The release scripts `build_dist.sh` and `build_dist.ps1` wrap the same build with the packaging steps CI uses.

## License

[MIT](LICENSE). Zlack isn't affiliated with Slack Technologies.
