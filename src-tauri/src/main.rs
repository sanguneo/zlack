#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use serde::Serialize;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::ToSocketAddrs,
    path::PathBuf,
    sync::{mpsc, Mutex},
    time::Duration,
};
use tauri::{
    ipc::CapabilityBuilder,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, PhysicalPosition, PhysicalSize, Position, Size, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tauri_plugin_updater::UpdaterExt;

mod downloads;
mod icons;
mod native_notifications;
mod notifications;
mod platform;
mod security;
mod sign_in;

pub(crate) fn exe_sibling(name: &str) -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
}

// Started offline, the webview would show nothing but a bare DNS error. Only a
// definite lookup failure counts as offline; a slow resolver keeps the normal path.
fn slack_reachable() -> bool {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let resolved = ("app.slack.com", 443)
            .to_socket_addrs()
            .map(|mut addrs| addrs.next().is_some())
            .unwrap_or(false);
        let _ = tx.send(resolved);
    });
    rx.recv_timeout(Duration::from_secs(3)).unwrap_or(true)
}

#[tauri::command]
fn load_user_css() -> Option<String> {
    exe_sibling("zlack.css").and_then(|path| std::fs::read_to_string(path).ok())
}

fn window_state_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("window-state"))
}

fn load_window_maximized(app: &tauri::AppHandle) -> bool {
    window_state_path(app)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|state| state.trim() == "maximized=true")
        .unwrap_or(false)
}

fn save_window_maximized(app: &tauri::AppHandle, maximized: bool) {
    if let Some(path) = window_state_path(app) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let value = if maximized {
            "maximized=true\n"
        } else {
            "maximized=false\n"
        };
        let _ = std::fs::write(path, value);
    }
}

fn save_window_maximized_from_window(app: &tauri::AppHandle, window: &tauri::Window) {
    if let Ok(maximized) = window.is_maximized() {
        save_window_maximized(app, maximized);
    }
}

#[derive(Clone, Default)]
struct BadgeInfo {
    state: String,
    title: String,
}

#[derive(Clone, Default)]
struct WorkspaceMeta {
    name: String,
    icon_image: String,
    icon_text: String,
    icon_color: String,
}

#[derive(Serialize)]
struct WorkspaceButtonInfo {
    team: String,
    active: bool,
    badge: String,
    name: Option<String>,
    icon_image: Option<String>,
    icon_text: Option<String>,
    icon_color: Option<String>,
}

#[derive(Serialize)]
struct WorkspaceStatus {
    active: Option<String>,
    workspaces: Vec<WorkspaceButtonInfo>,
}

const MAX_LOADED_WORKSPACES: usize = 2;
const TRAY_ID: &str = "main";
pub(crate) const BROWSER_ARGS: &str = "--disable-background-timer-throttling --disable-backgrounding-occluded-windows --disable-renderer-backgrounding";
const INIT_SCRIPT: &str = concat!(
    include_str!("../notification-bridge.cjs"),
    "\n",
    include_str!("../context-menu-bridge.cjs"),
    "\n",
    include_str!("../download-names.cjs"),
    "\n",
    include_str!("../download-transfer.cjs"),
    "\n",
    include_str!("../slack-navigation.cjs"),
    "\n",
    include_str!("../preload.js")
);

#[derive(Default)]
struct WorkspaceState {
    active_label: String,
    active_title: String,
    label_by_team: HashMap<String, String>,
    team_by_label: HashMap<String, String>,
    badges: HashMap<String, BadgeInfo>,
    meta_by_team: HashMap<String, WorkspaceMeta>,
    loaded_labels: VecDeque<String>,
    closing_labels: HashSet<String>,
}

fn user_agent() -> &'static str {
    if cfg!(target_os = "macos") {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36"
    } else {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36"
    }
}

fn workspace_label(team: &str) -> String {
    let safe: String = team
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("workspace-{}", safe)
}

fn active_window(app: &tauri::AppHandle) -> Option<WebviewWindow> {
    let label = app
        .try_state::<Mutex<WorkspaceState>>()
        .map(|state| {
            let state = state.lock().unwrap();
            if state.active_label.is_empty() {
                "main".to_string()
            } else {
                state.active_label.clone()
            }
        })
        .unwrap_or_else(|| "main".to_string());
    app.get_webview_window(&label)
        .or_else(|| app.get_webview_window("main"))
}

fn touch_loaded_label(state: &mut WorkspaceState, label: &str) {
    state.loaded_labels.retain(|existing| existing != label);
    state.loaded_labels.push_back(label.to_string());
}

fn set_label_team(state: &mut WorkspaceState, label: &str, team: &str) {
    if let Some(previous) = state
        .team_by_label
        .insert(label.to_string(), team.to_string())
    {
        if previous != team
            && state
                .label_by_team
                .get(&previous)
                .is_some_and(|old| old == label)
        {
            state.label_by_team.remove(&previous);
        }
    }
    state
        .label_by_team
        .insert(team.to_string(), label.to_string());
}

fn forget_workspace_label(state: &mut WorkspaceState, label: &str) {
    state.loaded_labels.retain(|existing| existing != label);
    state.closing_labels.remove(label);
    if let Some(team) = state.team_by_label.remove(label) {
        state.label_by_team.remove(&team);
        state.badges.remove(&team);
    }
    state.badges.remove(label);
}

fn evict_loaded_workspaces(app: &tauri::AppHandle) {
    let (labels, aggregate, title) = {
        let state = app.state::<Mutex<WorkspaceState>>();
        let mut state = state.lock().unwrap();
        let active_label = if state.active_label.is_empty() {
            "main".to_string()
        } else {
            state.active_label.clone()
        };
        state
            .loaded_labels
            .retain(|label| app.get_webview_window(label).is_some());

        let mut labels = Vec::new();
        while state.loaded_labels.len() > MAX_LOADED_WORKSPACES {
            let Some(pos) = state
                .loaded_labels
                .iter()
                .position(|label| label != &active_label)
            else {
                break;
            };
            let Some(label) = state.loaded_labels.remove(pos) else {
                break;
            };
            state.closing_labels.insert(label.clone());
            if let Some(team) = state.team_by_label.remove(&label) {
                state.label_by_team.remove(&team);
                state.badges.remove(&team);
            }
            state.badges.remove(&label);
            labels.push(label);
        }
        let (aggregate, title) = aggregate_badge(&state);
        (labels, aggregate, title)
    };

    for label in &labels {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.close();
        }
    }
    if !labels.is_empty() {
        apply_global_badge(app, &aggregate, &title);
    }
}

fn loaded_workspace_count(app: &tauri::AppHandle) -> usize {
    let state = app.state::<Mutex<WorkspaceState>>();
    let mut state = state.lock().unwrap();
    state
        .loaded_labels
        .retain(|label| app.get_webview_window(label).is_some());
    state.loaded_labels.len()
}

fn aggregate_badge(state: &WorkspaceState) -> (String, String) {
    let mut aggregate = "none";
    for badge in state.badges.values() {
        match (aggregate, badge.state.as_str()) {
            ("mention", _) => {}
            (_, "mention") => aggregate = "mention",
            ("none", "unread") => aggregate = "unread",
            _ => {}
        }
    }
    let title = if state.active_title.is_empty() {
        "Zlack".to_string()
    } else {
        state.active_title.clone()
    };
    (aggregate.to_string(), title)
}

fn apply_global_badge(app_handle: &tauri::AppHandle, state: &str, title: &str) {
    let title = if state == "mention" {
        format!("! {}", title)
    } else {
        title.to_string()
    };

    if let Some(window) = active_window(app_handle) {
        let _ = window.set_title(&title);
    }

    let icon: &tauri::image::Image = match state {
        "mention" => &icons::ICON_RED,
        "unread" => &icons::ICON_BLUE,
        _ => &icons::ICON_NORMAL,
    };
    if let Some(tray) = app_handle.tray_by_id(TRAY_ID) {
        #[cfg(target_os = "macos")]
        let _ = tray.set_icon_as_template(state != "mention" && state != "unread");
        let _ = tray.set_icon(Some(icon.clone()));
    }

    #[cfg(target_os = "windows")]
    if let Some(window) = active_window(app_handle) {
        let color = match state {
            "mention" => Some(icons::BADGE_RED),
            "unread" => Some(icons::BADGE_BLUE),
            _ => None,
        };
        let _ = window.set_overlay_icon(color.map(icons::overlay_icon));
    }
}

fn slack_window<'a>(
    app: &'a tauri::AppHandle,
    label: &str,
    url: WebviewUrl,
) -> tauri::Result<WebviewWindowBuilder<'a, tauri::Wry, AppHandle>> {
    let navigation_app = app.clone();
    let navigation_label = label.to_string();
    WebviewWindowBuilder::new(app, label, url)
        .additional_browser_args(BROWSER_ARGS)
        .user_agent(user_agent())
        .title("Zlack")
        .inner_size(1200.0, 800.0)
        .resizable(true)
        .initialization_script(INIT_SCRIPT)
        .disable_drag_drop_handler()
        .on_navigation(move |url| {
            sign_in::allow_navigation(&navigation_app, &navigation_label, url)
        })
        .on_page_load(sign_in::on_page_load)
        .icon(icons::ICON_WINDOW.clone())
}

// capabilities/slack.json covers app.slack.com and slack.com. A workspace that
// loads on its own host (acme.slack.com) gets the same commands there, in that
// window only.
fn allow_workspace_domain_ipc(app: &AppHandle, label: &str, domain: &str) -> tauri::Result<()> {
    if matches!(domain, "app.slack.com" | "slack.com") {
        return Ok(());
    }
    app.add_capability(
        CapabilityBuilder::new(format!("slack-{label}-{domain}"))
            .remote(format!("https://{domain}/*"))
            .window(label)
            .permission("slack-ipc"),
    )
}

fn create_workspace_window(
    app: &tauri::AppHandle,
    team: &str,
    label: &str,
    visible: bool,
    url: Option<String>,
) -> tauri::Result<WebviewWindow> {
    let target_url = url.unwrap_or_else(|| {
        if team.contains('.') {
            format!("https://{}/client", team)
        } else {
            format!("https://app.slack.com/client/{}", team)
        }
    });
    let target_url = security::parse_slack_url(&target_url).ok_or(
        tauri::Error::InvalidWebviewUrl("workspace URLs must use HTTPS on slack.com"),
    )?;
    if let Some(domain) = target_url.host_str() {
        allow_workspace_domain_ipc(app, label, domain)?;
    }
    let window = slack_window(app, label, WebviewUrl::External(target_url))?
        .visible(visible)
        .build()?;
    platform::set_default_download_folder(&window);
    platform::configure_login_fallback(&window);
    icons::apply_window_icon(&window);
    let _ = window.set_skip_taskbar(!visible);
    if !visible {
        // WebView2 may not fully initialize/network until a window has been shown at
        // least once. Warm hidden workspaces off-screen so their websocket/counts
        // start flowing, then hide them again before the user sees anything.
        let _ = window.set_position(Position::Physical(PhysicalPosition {
            x: -32000,
            y: -32000,
        }));
        let _ = window.show();
        let _ = window.hide();
    }
    Ok(window)
}

fn ensure_workspace_window(
    app: &tauri::AppHandle,
    team: &str,
    url: Option<String>,
) -> Option<String> {
    let label = {
        let state = app.state::<Mutex<WorkspaceState>>();
        let mut state = state.lock().unwrap();
        if let Some(label) = state.label_by_team.get(team) {
            label.clone()
        } else {
            let label = workspace_label(team);
            state.label_by_team.insert(team.to_string(), label.clone());
            state.team_by_label.insert(label.clone(), team.to_string());
            label
        }
    };

    if app.get_webview_window(&label).is_none()
        && create_workspace_window(app, team, &label, false, url).is_err()
    {
        return None;
    }

    {
        let state = app.state::<Mutex<WorkspaceState>>();
        let mut state = state.lock().unwrap();
        touch_loaded_label(&mut state, &label);
    }
    Some(label)
}

fn show_workspace_for_switch(window: &WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.show();
    // Re-add after showing. On Windows, adding a hidden WebView back to the
    // taskbar before it is visible can leave it missing from Alt-Tab.
    let _ = window.set_skip_taskbar(false);
    let _ = window.set_focus();
}

fn sync_hidden_workspace_geometry(app: &tauri::AppHandle, source: &tauri::Window) {
    let source_label = source.label().to_string();
    let labels = {
        let state = app.state::<Mutex<WorkspaceState>>();
        let state = state.lock().unwrap();
        if state.active_label != source_label {
            return;
        }
        state.team_by_label.keys().cloned().collect::<Vec<_>>()
    };
    let maximized = source.is_maximized().unwrap_or(false);
    let pos = source.outer_position().ok();
    let size = source.inner_size().ok();

    for label in labels {
        if label == source_label {
            continue;
        }
        if let Some(window) = app.get_webview_window(&label) {
            if maximized {
                let _ = window.maximize();
            } else {
                let _ = window.unmaximize();
                if let Some(pos) = pos {
                    let _ = window
                        .set_position(Position::Physical(PhysicalPosition { x: pos.x, y: pos.y }));
                }
                if let Some(size) = size {
                    let _ = window.set_size(Size::Physical(PhysicalSize {
                        width: size.width,
                        height: size.height,
                    }));
                }
            }
        }
    }
}

pub(crate) fn switch_to_workspace(app: &tauri::AppHandle, team: &str, url: Option<String>) {
    // Check the destination before touching any window or the active state: an
    // existing window skips create_workspace_window's check, and the script below
    // would assign the URL to window.location. A rejected URL keeps the screen.
    let validated_url = match url {
        Some(url) => match security::workspace_switch_url(team, &url) {
            Some(url) => Some(String::from(url)),
            None => return,
        },
        None => None,
    };

    let target_label = match ensure_workspace_window(app, team, validated_url.clone()) {
        Some(label) => label,
        None => return,
    };
    let current = active_window(app);
    let target = match app.get_webview_window(&target_label) {
        Some(window) => window,
        None => return,
    };
    let was_maximized = current
        .as_ref()
        .and_then(|window| window.is_maximized().ok())
        .unwrap_or(false);

    if let Some(current) = current.as_ref() {
        if current.label() != target_label {
            if was_maximized {
                let _ = target.maximize();
            } else {
                let _ = target.unmaximize();
                if let Ok(pos) = current.outer_position() {
                    let _ = target
                        .set_position(Position::Physical(PhysicalPosition { x: pos.x, y: pos.y }));
                }
                if let Ok(size) = current.inner_size() {
                    let _ = target.set_size(Size::Physical(PhysicalSize {
                        width: size.width,
                        height: size.height,
                    }));
                }
            }
        }
    }

    {
        let state = app.state::<Mutex<WorkspaceState>>();
        let mut state = state.lock().unwrap();
        state.active_label = target_label.clone();
        touch_loaded_label(&mut state, &target_label);
        if let Some(team) = state.team_by_label.get(&target_label) {
            if let Some(badge) = state.badges.get(team) {
                state.active_title = badge.title.clone();
            }
        } else if let Some(badge) = state.badges.get(&target_label) {
            state.active_title = badge.title.clone();
        }
    }

    if let Some(url) = validated_url {
        let js_url = format!("{:?}", url);
        let js = format!(
            r#"(function(url) {{
                if (window.location.href === url) return;
                if (window.__ZlackNavigateSlackUrl && window.__ZlackNavigateSlackUrl(url)) return;
                window.location.href = url;
            }})({0});"#,
            js_url
        );
        let _ = target.eval(&js);
    }

    if current.as_ref().map(|w| w.label()) != Some(target_label.as_str()) {
        show_workspace_for_switch(&target);
        if let Some(current) = current {
            let _ = current.hide();
        }
    } else {
        restore_window(&target);
    }

    let (state, title) = {
        let state = app.state::<Mutex<WorkspaceState>>();
        let state = state.lock().unwrap();
        aggregate_badge(&state)
    };
    apply_global_badge(app, &state, &title);
    sync_hidden_workspace_geometry(app, &target.as_ref().window());
    evict_loaded_workspaces(app);
    emit_workspace_status(app);
}

pub(crate) fn focus_workspace_label(app: &tauri::AppHandle, label: &str) -> Option<WebviewWindow> {
    let team = {
        let state = app.state::<Mutex<WorkspaceState>>();
        let state = state.lock().unwrap();
        state.team_by_label.get(label).cloned()
    };

    if let Some(team) = team {
        switch_to_workspace(app, &team, None);
        return app.get_webview_window(label);
    }

    let window = app.get_webview_window(label)?;
    restore_window(&window);
    Some(window)
}

fn trimmed_non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

fn build_workspace_status(state: &WorkspaceState, app: &tauri::AppHandle) -> WorkspaceStatus {
    let active_label = if state.active_label.is_empty() {
        "main".to_string()
    } else {
        state.active_label.clone()
    };
    let active = state.team_by_label.get(&active_label).cloned();

    let mut seen = HashSet::new();
    let mut workspaces = Vec::new();
    for loaded_label in state.loaded_labels.iter() {
        if state.closing_labels.contains(loaded_label)
            || app.get_webview_window(loaded_label).is_none()
        {
            continue;
        }
        let Some(team) = state.team_by_label.get(loaded_label).cloned() else {
            continue;
        };
        if !seen.insert(team.clone()) {
            continue;
        }
        let badge = state
            .badges
            .get(&team)
            .or_else(|| state.badges.get(loaded_label))
            .map(|badge| badge.state.clone())
            .unwrap_or_else(|| "none".to_string());
        let meta = state.meta_by_team.get(&team).cloned().unwrap_or_default();
        workspaces.push(WorkspaceButtonInfo {
            active: active.as_ref() == Some(&team) || loaded_label == &active_label,
            team,
            badge,
            name: trimmed_non_empty(Some(meta.name)),
            icon_image: trimmed_non_empty(Some(meta.icon_image)),
            icon_text: trimmed_non_empty(Some(meta.icon_text)),
            icon_color: trimmed_non_empty(Some(meta.icon_color)),
        });
    }

    WorkspaceStatus { active, workspaces }
}

fn emit_workspace_status(app: &tauri::AppHandle) {
    let status = {
        let state = app.state::<Mutex<WorkspaceState>>();
        let state = state.lock().unwrap();
        build_workspace_status(&state, app)
    };

    if let (Some(window), Ok(json)) = (active_window(app), serde_json::to_string(&status)) {
        let js = format!(
            "window.__ZlackWorkspaceStatus && window.__ZlackWorkspaceStatus({});",
            json
        );
        let _ = window.eval(&js);
    }
}

#[tauri::command]
fn update_workspace_meta(
    window: tauri::Window,
    app_handle: tauri::AppHandle,
    team: Option<String>,
    name: Option<String>,
    icon_image: Option<String>,
    icon_text: Option<String>,
    icon_color: Option<String>,
) {
    let label = window.label().to_string();
    {
        let state = app_handle.state::<Mutex<WorkspaceState>>();
        let mut state = state.lock().unwrap();
        let Some(team) =
            trimmed_non_empty(team).or_else(|| state.team_by_label.get(&label).cloned())
        else {
            return;
        };

        set_label_team(&mut state, &label, &team);

        let meta = state.meta_by_team.entry(team).or_default();
        if let Some(value) = trimmed_non_empty(name) {
            meta.name = value;
        }
        if let Some(value) = trimmed_non_empty(icon_image) {
            meta.icon_image = value;
        }
        if let Some(value) = trimmed_non_empty(icon_text) {
            meta.icon_text = value;
        }
        if let Some(value) = trimmed_non_empty(icon_color) {
            meta.icon_color = value;
        }
    }
    emit_workspace_status(&app_handle);
}

#[tauri::command]
fn workspace_status(
    window: tauri::Window,
    app_handle: tauri::AppHandle,
    current: Option<String>,
) -> WorkspaceStatus {
    let label = window.label().to_string();
    let state = app_handle.state::<Mutex<WorkspaceState>>();
    let mut state = state.lock().unwrap();

    if let Some(current) = trimmed_non_empty(current) {
        set_label_team(&mut state, &label, &current);
    }

    state
        .loaded_labels
        .retain(|label| app_handle.get_webview_window(label).is_some());

    build_workspace_status(&state, &app_handle)
}

#[tauri::command]
fn register_workspaces(
    window: tauri::Window,
    app_handle: tauri::AppHandle,
    teams: Vec<String>,
    active: Option<String>,
) {
    let active = active.filter(|team| !team.is_empty());
    let label = window.label().to_string();
    if let Some(active_team) = active.as_ref() {
        let state = app_handle.state::<Mutex<WorkspaceState>>();
        let mut state = state.lock().unwrap();
        set_label_team(&mut state, &label, active_team);
        touch_loaded_label(&mut state, &label);
        if state.active_label.is_empty() {
            state.active_label = "main".to_string();
        }
    }
    emit_workspace_status(&app_handle);

    let app = app_handle.clone();
    std::thread::spawn(move || {
        for team in teams {
            if active.as_ref() == Some(&team) {
                continue;
            }
            if loaded_workspace_count(&app) >= MAX_LOADED_WORKSPACES {
                break;
            }
            let _ = ensure_workspace_window(&app, &team, None);
            evict_loaded_workspaces(&app);
            emit_workspace_status(&app);
        }
    });
}

// Off the calling thread: switching may build a workspace window, which must
// not happen on the main thread a command or OS event handler runs on.
pub(crate) fn switch_to_workspace_in_background(
    app: &tauri::AppHandle,
    team: String,
    url: Option<String>,
) {
    let app = app.clone();
    std::thread::spawn(move || {
        switch_to_workspace(&app, &team, url);
    });
}

#[tauri::command]
fn switch_workspace(app_handle: tauri::AppHandle, team: String, url: Option<String>) {
    switch_to_workspace_in_background(&app_handle, team, url);
}

// Bridge from the Slack web app (see preload.js): reflects unread state onto the
// OS window title and the system-tray icon. Each workspace window reports its own
// state; Rust aggregates all workspaces red > blue > none.
//   state: "mention" (red) | "unread" (blue) | "none"
//   title: Slack's tab title with its own unread markers already stripped
#[tauri::command]
fn update_badge(
    window: tauri::Window,
    app_handle: tauri::AppHandle,
    state: String,
    title: String,
    _count: Option<u32>,
    team: Option<String>,
) {
    let (aggregate, active_title) = {
        let workspace_state = app_handle.state::<Mutex<WorkspaceState>>();
        let mut workspace_state = workspace_state.lock().unwrap();
        if workspace_state.active_label.is_empty() {
            workspace_state.active_label = "main".to_string();
        }

        let label = window.label().to_string();
        if workspace_state.closing_labels.contains(&label) {
            return;
        }
        touch_loaded_label(&mut workspace_state, &label);
        let key = team
            .clone()
            .or_else(|| workspace_state.team_by_label.get(&label).cloned())
            .unwrap_or_else(|| label.clone());
        if let Some(team) = team {
            set_label_team(&mut workspace_state, &label, &team);
        }

        workspace_state.badges.insert(
            key,
            BadgeInfo {
                state: state.clone(),
                title: title.clone(),
            },
        );
        if label == workspace_state.active_label {
            workspace_state.active_title = title.clone();
        }
        aggregate_badge(&workspace_state)
    };

    apply_global_badge(&app_handle, &aggregate, &active_title);
    emit_workspace_status(&app_handle);
}

// Helper: robustly restore window on Windows and macOS
fn restore_window(window: &WebviewWindow) {
    // 1. Unminimize (Restore geometry)
    if let Err(e) = window.unminimize() {
        eprintln!("Zlack: Failed to Unminimize: {}", e);
    }

    // 2. Force show (Unhide)
    if let Err(e) = window.show() {
        eprintln!("Zlack: Failed to Show: {}", e);
    }

    // 3. Ensure it stays in taskbar/Alt-Tab after it is visible.
    if let Err(e) = window.set_skip_taskbar(false) {
        eprintln!("Zlack: Failed to set_skip_taskbar: {}", e);
    }

    // 4. Force Focus (with hack for stubborn Windows)
    // Toggle Always On Top forces a z-order refresh
    let _ = window.set_always_on_top(true);
    if let Err(e) = window.set_focus() {
        eprintln!("Zlack: Failed to Focus: {}", e);
    }
    let _ = window.set_always_on_top(false);
}

async fn check_for_update(app: AppHandle) -> tauri_plugin_updater::Result<()> {
    let Some(update) = app.updater()?.check().await? else {
        return Ok(());
    };
    let install = app
        .dialog()
        .message(format!(
            "Zlack {} is available (current: {}). Install it now?",
            update.version, update.current_version
        ))
        .title("Update available")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Install".into(),
            "Later".into(),
        ))
        .blocking_show();
    if install {
        update.download_and_install(|_, _| {}, || {}).await?;
        app.restart();
    }
    Ok(())
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "show", "Show Zlack", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "Quit Zlack", true, None::<&str>)?,
        ],
    )?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icons::ICON_NORMAL.clone())
        .icon_as_template(true)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "quit" => {
                if let Some(window) = active_window(app) {
                    save_window_maximized_from_window(app, &window.as_ref().window());
                }
                std::process::exit(0);
            }
            "show" => {
                if let Some(window) = active_window(app) {
                    restore_window(&window);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                if let Some(window) = active_window(tray.app_handle()) {
                    restore_window(&window);
                }
            }
        })
        .build(app)?;
    Ok(())
}

fn on_window_event(window: &tauri::Window, event: &WindowEvent) {
    let app = window.app_handle();
    let label = window.label().to_string();
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            if sign_in::is_auth_window(&label) {
                return;
            }
            let closing_for_eviction = app
                .try_state::<Mutex<WorkspaceState>>()
                .map(|state| state.lock().unwrap().closing_labels.contains(&label))
                .unwrap_or(false);
            if !closing_for_eviction {
                save_window_maximized_from_window(app, window);
                let _ = window.hide();
                api.prevent_close();
            }
        }
        WindowEvent::Destroyed => {
            sign_in::on_window_destroyed(app, &label);
            if let Some(state) = app.try_state::<Mutex<WorkspaceState>>() {
                forget_workspace_label(&mut state.lock().unwrap(), &label);
            }
            emit_workspace_status(app);
        }
        WindowEvent::Resized(_)
        | WindowEvent::Moved(_)
        | WindowEvent::ScaleFactorChanged { .. } => {
            let is_active = app
                .try_state::<Mutex<WorkspaceState>>()
                .map(|state| {
                    let state = state.lock().unwrap();
                    let active = if state.active_label.is_empty() {
                        "main"
                    } else {
                        &state.active_label
                    };
                    active == label
                })
                .unwrap_or(label == "main");
            if is_active {
                save_window_maximized_from_window(app, window);
            }
            sync_hidden_workspace_geometry(app, window);
        }
        _ => {}
    }
}

fn main() {
    platform::prefer_private_webview2_runtime();

    tauri::Builder::default()
        .manage(Mutex::new(WorkspaceState::default()))
        .manage(downloads::DownloadState::default())
        .manage(Mutex::new(sign_in::SignInState::default()))
        // With its deep-link feature, single-instance hands a slack:// argument
        // of a second instance (Windows, Linux) to the deep-link plugin first.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = active_window(app) {
                restore_window(&window);
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .on_window_event(on_window_event)
        .setup(|app| {
            let handle = app.handle();
            // A slack:// link that started Zlack arrived before the listener.
            let mut launch_links = app
                .deep_link()
                .get_current()
                .ok()
                .flatten()
                .unwrap_or_default();
            // A slack://channel or slack://open link that started Zlack opens
            // its conversation in the main window instead of a second window.
            let launch_client_url = launch_links
                .iter()
                .position(|url| security::parse_workspace_link(url).is_some())
                .and_then(|index| security::parse_workspace_link(&launch_links.remove(index)))
                .map(|(_, client_url)| client_url);
            // Offline at launch: start on the bundled page, which opens Slack once it is reachable.
            let start_url = if slack_reachable() {
                let client_url =
                    launch_client_url.unwrap_or_else(|| "https://app.slack.com/client".to_string());
                WebviewUrl::External(client_url.parse()?)
            } else {
                WebviewUrl::App("index.html".into())
            };
            let window = slack_window(handle, "main", start_url)?
                .maximized(load_window_maximized(handle))
                .build()?;
            platform::set_default_download_folder(&window);
            platform::configure_login_fallback(&window);
            {
                let state = app.state::<Mutex<WorkspaceState>>();
                touch_loaded_label(&mut state.lock().unwrap(), "main");
            }
            icons::apply_window_icon(&window);
            build_tray(app)?;

            let deep_link_handle = handle.clone();
            app.deep_link().on_open_url(move |event| {
                sign_in::handle_deep_links(&deep_link_handle, event.urls());
            });
            if !launch_links.is_empty() {
                sign_in::handle_deep_links(handle, launch_links);
            }

            let handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = check_for_update(handle).await {
                    eprintln!("Zlack: Update check failed: {error}");
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            native_notifications::notify,
            native_notifications::update_notification_context,
            downloads::authorize_download,
            downloads::save_image,
            downloads::start_file_download,
            downloads::write_file_chunk,
            downloads::finish_file_download,
            downloads::cancel_file_download,
            downloads::open_downloads_folder,
            load_user_css,
            security::open_external_url,
            update_badge,
            update_workspace_meta,
            workspace_status,
            register_workspaces,
            switch_workspace
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
