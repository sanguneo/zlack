# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.8.1] - 2026-12-17

### Fixed

- **Links and downloads on Linux** ([#18](https://github.com/sanguneo/zlack/pull/18), thanks to @ericklv): Clicking a link could freeze Zlack on Linux, because `xdg-open` may not return while the browser stays open; links, the downloads folder and browser sign-in now open without waiting on every platform. On Linux, saving a file or image opens a "Save as" dialog (starting in Downloads, then the last folder used) and writes to exactly the path chosen; macOS and Windows keep the one-time approval and collision-safe `name (n).ext` names in Downloads. Slack file URLs the page cannot read (CORS) are downloaded natively with the session cookies, which go only to https `*.slack.com` hosts, following at most 5 https redirects under the 256 MiB limit. The image viewer's download button now uses the same flow, and cancelling the dialog stays silent.

## [1.8.0] - 2026-12-16

### Fixed

- **Signing in on Linux** ([#24](https://github.com/sanguneo/zlack/pull/24), ported from [#7](https://github.com/sanguneo/zlack/pull/7) by @dhabyx): On Linux, email or TOTP sign-in could end on a `slack://` navigation that WebKitGTK rejects with "The URL can't be shown". Zlack now retries once per view in the same window with `https://app.slack.com/client`, without passing on the link's query or token and without launching another program. macOS and Windows are unchanged.
- **Opening a third workspace** ([#21](https://github.com/sanguneo/zlack/pull/21)): Opening a third workspace closed one of the two loaded windows and removed its rail button and badge, often the startup workspace. The startup window is no longer unloaded; the workspace opened longest ago is, and badge updates no longer change that order. An unloaded workspace keeps its rail button, dimmed, with its last known mention or unread badge (a gray ring when unknown) and its tray state; clicking it or pressing Ctrl+number loads it again.

### Documentation

- **README** ([#27](https://github.com/sanguneo/zlack/pull/27)): README.md and README.ko.md rewritten in plain language, with every statement checked against the code and release assets.
- **Social preview image** ([#28](https://github.com/sanguneo/zlack/pull/28)): New `docs/og.png` built from the app icon, with its HTML source and a vector icon in `docs/og/`. It is also the image at the top of the README.

## [1.7.1] - 2026-12-16

### Fixed

- **Downloads over 256 KiB** ([#23](https://github.com/sanguneo/zlack/pull/23)): Every file larger than one 256 KiB chunk failed with `Download failed: TooLarge`, because the size pre-check counted the base64 `=` padding as payload bytes. Padding is now left out of the estimate; the exact check after decoding still rejects anything over the limit. Images saved at exactly the image size limit were refused for the same reason and now save too.
- **Cancelling a download is not a failure** ([#19](https://github.com/sanguneo/zlack/pull/19)): Pressing Cancel in the download approval dialog used to show `Download failed: ApprovalDeclined` (or `Image save failed` for images). A declined approval now ends quietly after the usual cleanup; real save errors still show a failure toast.
- **`slack://channel` and `slack://open` links** ([#22](https://github.com/sanguneo/zlack/pull/22)): Deep links of the documented forms `slack://open?team=<TEAM_ID>` and `slack://channel?team=<TEAM_ID>&id=<CHANNEL_ID>` now open that workspace and channel, both while Zlack is running and when the link launches it. Links with missing or malformed IDs are ignored as before and only bring the window forward.
- **Windows notification center clicks** ([#26](https://github.com/sanguneo/zlack/pull/26)): Clicking a notification from the Windows notification center (Win+N) now opens its conversation. Toasts carry a `slack://channel` launch link that goes through the deep-link handling above, and a click that arrives both as a toast activation and as a link opens the conversation only once. Toasts are built directly with the WinRT API instead of `tauri-winrt-notification`, which cannot set a launch link.
- **Opening a new workspace from the sign-in list** ([#25](https://github.com/sanguneo/zlack/pull/25)): After signing in to another workspace, the "Open" button for a workspace not yet in Zlack did nothing. Those `app.slack.com/t/<domain>/login/z-app-…` links are now treated as sign-in pages and open inside Zlack, next to the other workspaces.

## [1.7.0] - 2026-11-25

### Security

- **Workspace switching** ([#16](https://github.com/sanguneo/zlack/pull/16)): `switch_workspace` now checks its destination in Rust before touching any window, including a workspace window that is already open. The URL must be an HTTPS Slack `/client/<team>` page of the workspace being switched to; anything else leaves the current screen as it is. Before, an already-open window skipped the check and the URL went straight into `window.location`.
- **Downloads need your approval** ([#17](https://github.com/sanguneo/zlack/pull/17)): Saving an image or attachment asks once in a native dialog that names the file. The approval is a one-time token bound to that window and file name, so a script in the page cannot write to Downloads on its own.
- **Pinned release tools** ([#15](https://github.com/sanguneo/zlack/pull/15)): The Linux release job pins the GTK plugin to a reviewed commit and checks both downloaded packaging tools against SHA-256 hashes in `ci/pinned-tools.sha256` before it patches or runs them, ahead of the signing step.

### Fixed

- **Existing files are never overwritten** ([#17](https://github.com/sanguneo/zlack/pull/17)): Saves open the target with exclusive create and move on to `name (1)`, `name (2)`, … on a collision; when every name up to `(9999)` is taken the save fails instead of reusing an existing path.
- **Large attachments** ([#17](https://github.com/sanguneo/zlack/pull/17)): Attachments stream to disk in 256 KiB chunks through a temporary file instead of crossing IPC as one base64 payload. The 256 MiB limit is checked while receiving, and a cancelled or failed download removes its partial file.
- **Signing in with Google or SSO** ([#13](https://github.com/sanguneo/zlack/issues/13), [#14](https://github.com/sanguneo/zlack/pull/14)): Google refuses to sign in inside an embedded webview, so "Sign in with Google" could never finish in Zlack. As in the official Slack desktop app, Google sign-in now continues in the default browser at `slack.com/ssb/signin`, and SAML single sign-on asks whether to continue there or stay in Zlack. Zlack handles the `slack://` magic-login link that the browser hands back: it asks you to confirm the workspace, redeems the link once in a separate hidden window, ignores duplicate and late callbacks, and returns to the channel you were on. If the official Slack app is installed too, the browser may hand the link to it instead; the README explains how to choose Zlack as the `slack://` handler. Email sign-in still works inside Zlack.

### Changed

- **CI runs the tests** ([#15](https://github.com/sanguneo/zlack/pull/15)): Pull requests on Windows, macOS and Linux now run `cargo test --locked` and the Node tests (`npm test`) after Clippy and the build.
- **Version sync fails loudly** ([#15](https://github.com/sanguneo/zlack/pull/15)): `scripts/update-version.js` updates only the `[package]` version in `Cargo.toml` and exits with an error when a version is missing or was not written.

## [1.6.0] - 2026-10-27

### Changed

- **Tauri 2**: Migrated from Tauri 1 to Tauri 2. Remote IPC for Slack windows is now granted through `src-tauri/capabilities/slack.json` (app.slack.com and slack.com) plus a runtime capability for a workspace window's own host, the same domains as before; any command not listed is denied. The tray, updater (`tauri-plugin-updater` with an install prompt), and single-instance handling use the v2 APIs. Linux builds now need `webkit2gtk-4.1`, and the Rust toolchain is no longer pinned to 1.92.
- **Windows taskbar badge**: The overlay dot uses Tauri's built-in `set_overlay_icon` in place of the hand-rolled `ITaskbarList3` code. The unused overlay digit renderer was removed.
- **Updates from 1.5.x**: Updater bundles keep the v1 formats (`createUpdaterArtifacts: "v1Compatible"`), and releases are signed with the same key from the existing `TAURI_PRIVATE_KEY` / `TAURI_KEY_PASSWORD` secrets, so current installs update to this version as usual.

## [1.5.6] - 2026-10-26

### Fixed

- **Adding a workspace on macOS** ([#9](https://github.com/sanguneo/zlack/issues/9), [#10](https://github.com/sanguneo/zlack/pull/10)): "Add a workspace", "Find workspaces", and the other sign-in flows Slack opens in a new window used to do nothing on macOS. They now open inside the Zlack window, so a second workspace can be signed in to without leaving the app. Only `https:` Slack URLs are opened in-app; anything else, including look-alike hosts, still goes to the external browser. Thanks to @abhishakenp.

## [1.5.5] - 2026-10-06

### Fixed

- **AppImage without libfuse2**: The AppImage now ships with the static type2-runtime, so it runs on distributions that no longer install libfuse2 by default (Ubuntu 22.04+, Fedora, and others) instead of failing with `AppImages require FUSE to run`. The Tauri v1 bundler's own AppImage plugin embedded the legacy runtime; the build now places a current `linuxdeploy-plugin-appimage` next to linuxdeploy so it is used instead.
- **Tiny UI on HiDPI Wayland (AppImage)**: Release AppImages no longer force `GDK_BACKEND=x11`; they prefer Wayland and fall back to X11, matching local `build_dist.sh` builds. Set `ZLACK_GDK_BACKEND=x11` to force X11.
- **Starting offline**: Launching Zlack without a connection used to show a blank window with a DNS error. It now shows a Zlack screen that says Slack can't be reached, retries every few seconds and when the system comes back online, and opens Slack as soon as it is reachable.

## [1.5.4] - 2026-09-08

### Fixed

- **Non-ASCII attachment names**: Slack rewrites every non-ASCII byte of a file name to `_` in its download URL (`대리결재.fig` becomes `____________.fig`), which left nothing to name the file with, so those downloads all landed as `slack-file.fig`. The name is now read from the download button's `aria-label`, which carries the real name in every locale — including Korean, where the verb follows the name (`"대리결재.fig 다운로드"`) instead of preceding it.
- **Downloaded file names**: Saves now carry the real file name. Slack serves thumbnails as `image_720.png` and attachment links that end in `/download`, so every save used to land on the same name and pile up as `image_720 (1).png`, `image_720 (2).png`. The name is now taken from the response's `Content-Disposition`, then the surrounding markup (download link, file card title, image `alt`), then the URL, and only a nameless save falls back to a timestamped `slack-file-…` name. Characters that are legal on disk — parentheses, `+`, `!`, `&` — are no longer replaced with `_`.
- **Where a download went**: Saving an image or attachment now confirms with an in-app toast showing the full path it was written to; clicking the toast opens that folder. Attachment downloads previously reported nothing at all on success.

## [1.5.2] - 2026-08-14

### Added

- **Automatic updates**: The Tauri updater is enabled and points at `latest.json` from the newest published GitHub Release. Installed applications check it at startup and offer the update through Tauri's built-in dialog. The release workflow signs the updater bundles with the repository's private key and uploads `latest.json` alongside the installers, so only 1.5.2 and later can update in place — earlier versions have to be reinstalled once. See `docs/auto-update.md`.

## [1.5.1] - 2026-08-14

### Fixed

- **Image context menu actions**: `Save`, `Copy`, and `Downloads` now run before Slack's page-level pointer handlers can intercept them, and the shorter labels keep the menu compact.

## [1.5.0] - 2026-08-14

### Added

- **Right-click image download**: Right-clicking an image in Slack now shows a **Save image** menu that fetches the image with the session's own cookies — so authenticated `files.slack.com` images save correctly — writes it to the Downloads folder, and confirms with an **Image saved** notification. The save is routed through the native layer, so it also works on macOS/Linux, where the WebView's own download path did nothing.
- **Attachment downloads**: Clicking a Slack attachment download link (PDF, ZIP, ...) now fetches the file inside the page with the session's own cookies and saves it to the Downloads folder through the native layer — so downloads work on macOS/Linux too — confirming with a **File saved** notification. Files are capped at 256 MiB, and failures surface as an in-app toast instead of being silently dropped.
- **Copy image**: The image context menu gained a **Copy image** entry that puts the actual image data (converted to PNG when needed) on the clipboard, ready to paste into other apps.
- **Open Downloads folder**: The image context menu also gained an **Open Downloads folder** entry that reveals the Downloads folder in the OS file manager, creating it first if needed.

### Fixed

- **Default download folder**: Windows now targets the real Downloads folder (`FOLDERID_Downloads`) for WebView2 downloads instead of the Desktop.

## [1.4.0] - 2026-08-12

### Added

- **Cross-platform notification activation**: macOS notification clicks and Linux default actions now restore the originating workspace and use the same activation bridge as Windows.

### Fixed

- **In-app notification routing**: Native notification clicks are delivered back to the matching Slack `Notification` object, allowing Slack to perform its own DM/channel transition instead of forcing a full-page URL navigation.
- **Concurrent notification context**: Telemetry contexts and notifications are matched one-to-one by event order and time, preventing overlapping alerts from reusing or stealing another alert's team/channel target.
- **Desktop notification startup**: Notification permission and native IPC are resolved after Tauri initializes, preventing Slack alerts from being silently skipped on Windows.

## [1.3.2] - 2026-08-11

### Security
- **Workspace URL validation**: Remote IPC is now granted only to credential-free HTTPS URLs on slack.com or its subdomains, blocking lookalike domains such as evilslack.com.
- **External link boundary**: Replaced the remote page's global shell capability with a typed Rust command that opens only credential-free HTTP(S) URLs and rejects file/custom protocols.
- **Reduced remote capabilities**: Removed the Tauri frontend shell and notification allowlists while preserving native notifications through direct platform APIs.

## [1.3.1] - 2026-07-06

### Added
- **Customization files**: `zlack.css` next to the executable is injected into Slack, `zlack.png` / `zlack.ico` can override the running window/taskbar/tray icon, and `zlack-taskbar.png` can override only the Windows taskbar icon.

## [1.2.0] - 2026-06-19

### Added
- **Unread Badges** ([#3](https://github.com/sanguneo/zlack/issues/3)): Zlack now mirrors Slack's unread state without relying on popup notifications — red for unread DMs / @mentions, blue for other unread messages. It is shown in three places: the system-tray icon swaps to a badged variant, the **Windows taskbar button gets an overlay badge** (`ITaskbarList3::SetOverlayIcon`, stamped with the unread DM/mention count when available), and the window title is prefixed with `!` when there are unread DMs / mentions. Detection is driven from the Slack tab title in `preload.js`; native rendering lives in `main.rs`.
- **Private WebView2 Runtime Support** ([#2](https://github.com/sanguneo/zlack/issues/2)): On Windows, Zlack now uses a private `webview2-runtime` folder next to the executable when present, otherwise it falls back to the shared system WebView2 runtime. This lets users scope a software-firewall rule to Zlack without requiring a separate fixed-runtime build.

### Changed
- **Notification context correlation**: `preload.js` now timestamps captured Slack telemetry and only attaches a team/channel to a notification when that context was captured close in time to it, so a notification without its own context no longer inherits the previously captured channel.
- **Tray icon startup**: The tray icon is normalised to the rendered 32px base at launch, so the larger bundled icon no longer briefly flashes before the first unread-state update.

### Fixed
- **Windows build script**: `npm run build:dist:windows` invoked a non-existent `tauri build:windows` subcommand and never actually built; it now runs `tauri build` and fails fast on a non-zero exit code.
- **Notification shim**: `Notification.removeEventListener` discarded its filtered result and never removed click handlers; it now reassigns the handler list.

### Removed
- **Starter scaffolding**: Removed the leftover Tauri template (`greet` demo `main.js`, `styles.css`, sample SVG assets) from `src/`; the bundled `index.html` is now a minimal branded splash placeholder.
- **Unused crate metadata**: Dropped the redundant `notification` Cargo feature (already covered by `notification-all`) and the unused `serde` and `serde_json` Windows dependencies. (The `windows` crate is retained — it now powers the taskbar overlay badge.)

## [1.1.2] - 2026-01-21

### Added
- **Automated Version Sync**: Implemented `scripts/update-version.js` to automatically sync `Cargo.toml` and `tauri.conf.json` versions with `package.json` before builds.

### Changed
- **Navigation Logic**: Refined notification handling to strictly navigate to the channel ONLY when the notification is clicked. Focusing the window independently no longer triggers channel navigation.
- **Build Process**: `npm run tauri` commands now execute the version synchronization script first via `pretauri`.

## [1.1.1] - 2026-01-12

### Added
- **User-Agent Injection**: Added Chrome 143+ User-Agent to fix "Browser Not Supported" errors on macOS/Windows.
- **Main Thread Architecture**: Implemented `run_on_main_thread` for notification toasts to ensure COM listener persistence.
- **Focus Hack**: Added "Always-On-Top" toggle strategy to force window foreground focus on Windows.

### Changed
- **Application Icon**: Updated to new brand logo across all formats (ICO, ICNS, PNG).
- **Close Behavior**: Clicking 'X' now hides the window to the System Tray instead of minimizing, improving restoration reliability.
- **Documentation**: Updated `README.md` with new architecture details and installation instructions.
- **Cleanup**: Removed `chrono` dependency and stripped verbose comments/logs from `main.rs` and `preload.js`.

### Fixed
- **Notification Clicks**: Resolved issue where clicking a notification failed to restore/focus the window from the tray.
- **Link Handling**: Fixed issue where internal Slack links (e.g., workspace sign-in) with `target="_blank"` unintendedly opened in the external system browser.
- **Rust Ownership**: Fixed `app_handle` borrow checker errors in the notification callback closure.

## [1.1.0] - 2026-01-09
- Initial Release
