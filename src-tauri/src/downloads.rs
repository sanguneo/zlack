// allow: SIZE_OK - download persistence is one boundary with shared naming and cleanup invariants.
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

use base64::Engine as _;
use serde::Serialize;
use tauri::{Manager, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use url::Url;

/// Hard cap on a single decoded image. Slack images are far smaller; this only
/// guards against a pathological payload coming from the page.
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const FILE_CHUNK_BYTES: usize = 256 * 1024;
const MAX_COLLISION_SUFFIX: u32 = 9999;
const MAX_REDIRECTS: usize = 5;
const DEFAULT_STEM: &str = "slack-image";
const DEFAULT_FILE_STEM: &str = "slack-file";

#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "message")]
pub(crate) enum SaveError {
    EmptyData,
    InvalidData,
    TooLarge,
    ApprovalDeclined,
    Unauthorized,
    TransferNotFound,
    ChunkOutOfOrder,
    NameExhausted,
    NoDownloadDir,
    WriteFailed(String),
    InvalidUrl,
    FetchFailed(String),
    OpenFailed(String),
    StateFailed,
}

/// Where an approved save lands.
#[derive(Clone, Debug, PartialEq)]
enum SaveTarget {
    /// Exact path picked in the Linux save dialog, which already confirmed any overwrite.
    Chosen(PathBuf),
    /// A folder (Downloads); the file gets the next free `name (n).ext`.
    Folder(PathBuf),
}

impl SaveTarget {
    fn dir(&self) -> Result<&Path, SaveError> {
        match self {
            Self::Chosen(path) => path.parent().ok_or(SaveError::NoDownloadDir),
            Self::Folder(dir) => Ok(dir),
        }
    }
}

struct Approval {
    owner: String,
    filename: String,
    target: SaveTarget,
}

struct PendingTransfer {
    owner: String,
    file: Option<File>,
    temp_path: Option<PathBuf>,
    target: SaveTarget,
    stem: String,
    extension: Option<String>,
    next_chunk: u32,
    bytes_written: u64,
}

impl Drop for PendingTransfer {
    fn drop(&mut self) {
        self.file.take();
        if let Some(path) = self.temp_path.take() {
            if let Err(error) = std::fs::remove_file(&path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("Zlack: failed to remove partial download: {error}");
                }
            }
        }
    }
}

#[derive(Default)]
struct DownloadSessions {
    approvals: HashMap<String, Approval>,
    transfers: HashMap<String, PendingTransfer>,
}

pub(crate) struct DownloadState {
    sessions: Mutex<DownloadSessions>,
    max_file_bytes: u64,
    last_dir: Mutex<Option<PathBuf>>,
}

impl Default for DownloadState {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(DownloadSessions::default()),
            max_file_bytes: MAX_FILE_BYTES,
            last_dir: Mutex::new(None),
        }
    }
}

impl DownloadState {
    fn approve(
        &self,
        owner: &str,
        filename: &str,
        target: SaveTarget,
    ) -> Result<String, SaveError> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| SaveError::StateFailed)?;
        let token = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.sessions
            .lock()
            .map_err(|_| SaveError::StateFailed)?
            .approvals
            .insert(
                token.clone(),
                Approval {
                    owner: owner.to_string(),
                    filename: filename.to_string(),
                    target,
                },
            );
        Ok(token)
    }

    fn consume_approval(
        sessions: &mut DownloadSessions,
        owner: &str,
        token: &str,
        filename: &str,
    ) -> Result<SaveTarget, SaveError> {
        let approval = sessions
            .approvals
            .get(token)
            .ok_or(SaveError::Unauthorized)?;
        if approval.owner != owner || approval.filename != filename {
            return Err(SaveError::Unauthorized);
        }
        let approval = sessions
            .approvals
            .remove(token)
            .ok_or(SaveError::Unauthorized)?;
        Ok(approval.target)
    }

    fn begin(&self, owner: &str, token: &str, filename: &str) -> Result<String, SaveError> {
        let mut sessions = self.sessions.lock().map_err(|_| SaveError::StateFailed)?;
        let target = Self::consume_approval(&mut sessions, owner, token, filename)?;
        let temp_path = temp_path_for(&target, token)?;
        let stem = sanitize_stem(filename, DEFAULT_FILE_STEM);
        let extension = file_extension(filename);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&temp_path)
            .map_err(|error| SaveError::WriteFailed(error.to_string()))?;
        sessions.transfers.insert(
            token.to_string(),
            PendingTransfer {
                owner: owner.to_string(),
                file: Some(file),
                temp_path: Some(temp_path),
                target,
                stem,
                extension,
                next_chunk: 0,
                bytes_written: 0,
            },
        );
        Ok(token.to_string())
    }

    fn write_chunk(
        &self,
        owner: &str,
        transfer_id: &str,
        chunk_index: u32,
        data_base64: &str,
    ) -> Result<(), SaveError> {
        let mut sessions = self.sessions.lock().map_err(|_| SaveError::StateFailed)?;
        if sessions
            .transfers
            .get(transfer_id)
            .is_none_or(|transfer| transfer.owner != owner)
        {
            return Err(SaveError::Unauthorized);
        }
        let mut transfer = sessions
            .transfers
            .remove(transfer_id)
            .ok_or(SaveError::TransferNotFound)?;
        if transfer.next_chunk != chunk_index {
            return Err(SaveError::ChunkOutOfOrder);
        }
        let data = decode_base64_payload(data_base64, FILE_CHUNK_BYTES)?;
        let chunk_len = u64::try_from(data.len()).map_err(|_| SaveError::TooLarge)?;
        let next_size = transfer
            .bytes_written
            .checked_add(chunk_len)
            .ok_or(SaveError::TooLarge)?;
        if next_size > self.max_file_bytes {
            return Err(SaveError::TooLarge);
        }
        transfer
            .file
            .as_mut()
            .ok_or(SaveError::StateFailed)?
            .write_all(&data)
            .map_err(|error| SaveError::WriteFailed(error.to_string()))?;
        transfer.bytes_written = next_size;
        transfer.next_chunk = transfer
            .next_chunk
            .checked_add(1)
            .ok_or(SaveError::ChunkOutOfOrder)?;
        sessions.transfers.insert(transfer_id.to_string(), transfer);
        Ok(())
    }

    fn finish(&self, owner: &str, transfer_id: &str) -> Result<PathBuf, SaveError> {
        let mut sessions = self.sessions.lock().map_err(|_| SaveError::StateFailed)?;
        if sessions
            .transfers
            .get(transfer_id)
            .is_none_or(|transfer| transfer.owner != owner)
        {
            return Err(SaveError::Unauthorized);
        }
        let mut transfer = sessions
            .transfers
            .remove(transfer_id)
            .ok_or(SaveError::TransferNotFound)?;
        drop(sessions);
        if transfer.bytes_written == 0 {
            return Err(SaveError::EmptyData);
        }
        let mut source = transfer.file.take().ok_or(SaveError::StateFailed)?;
        source
            .flush()
            .and_then(|()| source.sync_all())
            .map_err(|error| SaveError::WriteFailed(error.to_string()))?;
        drop(source);
        let temp_path = transfer.temp_path.as_ref().ok_or(SaveError::StateFailed)?;
        let target = place_file(
            temp_path,
            &transfer.target,
            &transfer.stem,
            transfer.extension.as_deref(),
        )?;
        transfer.temp_path = None;
        self.remember_dir(&target);
        Ok(target)
    }

    fn remember_dir(&self, target: &Path) {
        if let (Some(dir), Ok(mut last_dir)) = (target.parent(), self.last_dir.lock()) {
            *last_dir = Some(dir.to_path_buf());
        }
    }

    fn last_dir(&self) -> Option<PathBuf> {
        self.last_dir.lock().ok().and_then(|dir| dir.clone())
    }

    fn cancel(&self, owner: &str, token: &str) -> Result<(), SaveError> {
        let mut sessions = self.sessions.lock().map_err(|_| SaveError::StateFailed)?;
        if sessions
            .approvals
            .get(token)
            .is_some_and(|approval| approval.owner == owner)
        {
            sessions.approvals.remove(token);
            return Ok(());
        }
        if sessions
            .transfers
            .get(token)
            .is_some_and(|transfer| transfer.owner == owner)
        {
            sessions.transfers.remove(token);
            return Ok(());
        }
        Err(SaveError::TransferNotFound)
    }
}

// Off the main thread: dialogs are driven from the main thread, so a sync
// command here would deadlock or freeze every window.
#[tauri::command(async)]
pub(crate) fn authorize_download(
    window: WebviewWindow,
    state: tauri::State<'_, DownloadState>,
    filename: Option<String>,
    mime: Option<String>,
) -> Result<String, SaveError> {
    let filename = filename.unwrap_or_default();
    // Linux gets a "Save as" dialog; macOS and Windows keep saving into Downloads.
    let target = if cfg!(target_os = "linux") {
        choose_save_path(
            &window,
            &state,
            &filename,
            mime.as_deref().unwrap_or_default(),
        )?
    } else {
        confirm_save_to_downloads(&window, &filename)?
    };
    state.approve(window.label(), &filename, target)
}

fn choose_save_path(
    window: &WebviewWindow,
    state: &DownloadState,
    filename: &str,
    mime: &str,
) -> Result<SaveTarget, SaveError> {
    let start_dir = match state.last_dir().filter(|dir| dir.is_dir()) {
        Some(dir) => dir,
        None => downloads_dir(window.app_handle())?,
    };
    let path = window
        .app_handle()
        .dialog()
        .file()
        .set_parent(window)
        .set_title("Save file")
        .set_directory(start_dir)
        .set_file_name(suggested_file_name(filename, mime))
        .blocking_save_file()
        .ok_or(SaveError::ApprovalDeclined)?
        .into_path()
        .map_err(|_| SaveError::NoDownloadDir)?;
    Ok(SaveTarget::Chosen(path))
}

fn confirm_save_to_downloads(
    window: &WebviewWindow,
    filename: &str,
) -> Result<SaveTarget, SaveError> {
    let display_name = if filename.trim().is_empty() {
        DEFAULT_FILE_STEM
    } else {
        filename
    };
    let approved = window
        .app_handle()
        .dialog()
        .message(format!("Save {display_name} to Downloads?"))
        .title("Download file")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Save".into(),
            "Cancel".into(),
        ))
        .blocking_show();
    if !approved {
        return Err(SaveError::ApprovalDeclined);
    }
    Ok(SaveTarget::Folder(downloads_dir(window.app_handle())?))
}

/// Persist an image the page already fetched (with its own cookies) into the
/// user's Downloads folder. The bytes arrive base64-encoded because the WebView
/// is the only context that can read authenticated `files.slack.com` images,
/// and JSON IPC makes a compact string cheaper than a raw byte array.
#[tauri::command(async)]
pub(crate) fn save_image(
    window: WebviewWindow,
    state: tauri::State<'_, DownloadState>,
    app_handle: tauri::AppHandle,
    authorization: String,
    filename: Option<String>,
    mime: Option<String>,
    data_base64: String,
) -> Result<String, SaveError> {
    let filename = filename.unwrap_or_default();
    let target = state.consume_for_save(window.label(), &authorization, &filename)?;
    let data = decode_base64_payload(&data_base64, MAX_IMAGE_BYTES)?;
    let mime = mime.unwrap_or_default();
    let stem = sanitize_stem(&filename, DEFAULT_STEM);
    let extension = image_extension(&data, &mime, &filename);
    let target = write_target(&target, &authorization, &stem, Some(extension), &data)?;
    state.remember_dir(&target);

    notify_saved(&app_handle, "Image saved", &target, DEFAULT_STEM);
    Ok(target.to_string_lossy().into_owned())
}

#[tauri::command(async)]
pub(crate) fn start_file_download(
    window: WebviewWindow,
    state: tauri::State<'_, DownloadState>,
    authorization: String,
    filename: Option<String>,
) -> Result<String, SaveError> {
    let filename = filename.unwrap_or_default();
    state.begin(window.label(), &authorization, &filename)
}

#[tauri::command(async)]
pub(crate) fn write_file_chunk(
    window: WebviewWindow,
    state: tauri::State<'_, DownloadState>,
    transfer_id: String,
    chunk_index: u32,
    data_base64: String,
) -> Result<(), SaveError> {
    state.write_chunk(window.label(), &transfer_id, chunk_index, &data_base64)
}

#[tauri::command(async)]
pub(crate) fn finish_file_download(
    window: WebviewWindow,
    state: tauri::State<'_, DownloadState>,
    app_handle: tauri::AppHandle,
    transfer_id: String,
) -> Result<String, SaveError> {
    let target = state.finish(window.label(), &transfer_id)?;
    notify_saved(&app_handle, "File saved", &target, DEFAULT_FILE_STEM);
    Ok(target.to_string_lossy().into_owned())
}

#[tauri::command]
pub(crate) fn cancel_file_download(
    window: WebviewWindow,
    state: tauri::State<'_, DownloadState>,
    transfer_id: String,
) -> Result<(), SaveError> {
    state.cancel(window.label(), &transfer_id)
}

/// Download a Slack file in Rust with the WebView's own cookies, for URLs the page cannot read (CORS).
#[tauri::command]
pub(crate) async fn download_slack_file(
    window: WebviewWindow,
    state: tauri::State<'_, DownloadState>,
    app_handle: tauri::AppHandle,
    authorization: String,
    filename: Option<String>,
    url: String,
) -> Result<String, SaveError> {
    let filename = filename.unwrap_or_default();
    let url = crate::security::parse_slack_url(&url).ok_or(SaveError::InvalidUrl)?;
    let target = state.consume_for_save(window.label(), &authorization, &filename)?;
    let mut response = fetch_with_session(&window, url).await?;
    let temp_path = temp_path_for(&target, &authorization)?;
    let stem = sanitize_stem(&filename, DEFAULT_FILE_STEM);
    let extension = file_extension(&filename);
    let placed = match stream_to_file(&mut response, &temp_path, state.max_file_bytes).await {
        Ok(()) => place_file(&temp_path, &target, &stem, extension.as_deref()),
        Err(error) => Err(error),
    };
    let target = placed.inspect_err(|_| remove_partial_file(&temp_path))?;
    state.remember_dir(&target);
    notify_saved(&app_handle, "File saved", &target, DEFAULT_FILE_STEM);
    Ok(target.to_string_lossy().into_owned())
}

// Follows redirects by hand so session cookies are only ever sent to slack.com hosts.
async fn fetch_with_session(
    window: &WebviewWindow,
    mut url: Url,
) -> Result<reqwest::Response, SaveError> {
    let fetch_error = |error: reqwest::Error| SaveError::FetchFailed(error.to_string());
    let client = reqwest::Client::builder()
        .user_agent(crate::user_agent())
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(fetch_error)?;
    let mut redirects = 0;
    loop {
        let mut request = client.get(url.clone());
        if hop_gets_cookies(&url) {
            let cookies = window
                .cookies_for_url(url.clone())
                .map_err(|error| SaveError::FetchFailed(error.to_string()))?;
            let header = cookies
                .iter()
                .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
                .collect::<Vec<_>>()
                .join("; ");
            if !header.is_empty() {
                request = request.header(reqwest::header::COOKIE, header);
            }
        }
        let response = request.send().await.map_err(fetch_error)?;
        if !response.status().is_redirection() {
            return response.error_for_status().map_err(fetch_error);
        }
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| SaveError::FetchFailed("redirect without location".into()))?;
        redirects += 1;
        url = redirect_target(&url, location, redirects)?;
    }
}

// Session cookies are only ever attached to https Slack hosts.
fn hop_gets_cookies(url: &Url) -> bool {
    crate::security::parse_slack_url(url.as_str()).is_some()
}

// Next hop of a redirect: resolved against the current URL, https only, at most MAX_REDIRECTS.
fn redirect_target(current: &Url, location: &str, redirects: usize) -> Result<Url, SaveError> {
    if redirects > MAX_REDIRECTS {
        return Err(SaveError::FetchFailed("too many redirects".into()));
    }
    let next = current.join(location).map_err(|_| SaveError::InvalidUrl)?;
    if next.scheme() != "https" {
        return Err(SaveError::InvalidUrl);
    }
    Ok(next)
}

async fn stream_to_file(
    response: &mut reqwest::Response,
    temp_path: &Path,
    max_bytes: u64,
) -> Result<(), SaveError> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes)
    {
        return Err(SaveError::TooLarge);
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp_path)
        .map_err(|error| SaveError::WriteFailed(error.to_string()))?;
    let mut written: u64 = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| SaveError::FetchFailed(error.to_string()))?
    {
        written = written.saturating_add(chunk.len() as u64);
        if written > max_bytes {
            return Err(SaveError::TooLarge);
        }
        file.write_all(&chunk)
            .map_err(|error| SaveError::WriteFailed(error.to_string()))?;
    }
    if written == 0 {
        return Err(SaveError::EmptyData);
    }
    file.sync_all()
        .map_err(|error| SaveError::WriteFailed(error.to_string()))
}

/// Reveal the folder of the last saved file (or Downloads) in the OS file manager.
// async: runs off the main thread so a slow OS opener never freezes the UI.
#[tauri::command(async)]
pub(crate) fn open_downloads_folder(
    state: tauri::State<'_, DownloadState>,
    app_handle: tauri::AppHandle,
) -> Result<(), SaveError> {
    let dir = match state.last_dir().filter(|dir| dir.is_dir()) {
        Some(dir) => dir,
        None => downloads_dir(&app_handle)?,
    };
    open::that_detached(&dir).map_err(|error| SaveError::OpenFailed(error.to_string()))
}

fn decode_base64_payload(data_base64: &str, max_bytes: usize) -> Result<Vec<u8>, SaveError> {
    if data_base64.is_empty() {
        return Err(SaveError::EmptyData);
    }
    // base64 expands the payload ~4:3; reject obvious oversizes before decoding.
    // Trailing '=' padding carries no bytes, so a chunk of exactly `max_bytes`
    // (e.g. 262144 -> 349528 chars ending in "==") must not be counted as larger.
    let padding = data_base64
        .bytes()
        .rev()
        .take(2)
        .take_while(|&byte| byte == b'=')
        .count();
    if (data_base64.len() / 4 * 3).saturating_sub(padding) > max_bytes {
        return Err(SaveError::TooLarge);
    }

    let data = base64::engine::general_purpose::STANDARD
        .decode(data_base64.as_bytes())
        .map_err(|_| SaveError::InvalidData)?;
    if data.is_empty() {
        return Err(SaveError::EmptyData);
    }
    if data.len() > max_bytes {
        return Err(SaveError::TooLarge);
    }
    Ok(data)
}

impl DownloadState {
    fn consume_for_save(
        &self,
        owner: &str,
        token: &str,
        filename: &str,
    ) -> Result<SaveTarget, SaveError> {
        let mut sessions = self.sessions.lock().map_err(|_| SaveError::StateFailed)?;
        Self::consume_approval(&mut sessions, owner, token, filename)
    }
}

// Hidden temp file next to the destination, so the final rename stays on one filesystem.
fn temp_path_for(target: &SaveTarget, token: &str) -> Result<PathBuf, SaveError> {
    Ok(target.dir()?.join(format!(".zlack-download-{token}.part")))
}

// Moves a finished temp file into place: the chosen path as is, or the next free name in the folder.
fn place_file(
    temp_path: &Path,
    target: &SaveTarget,
    stem: &str,
    extension: Option<&str>,
) -> Result<PathBuf, SaveError> {
    let destination = match target {
        SaveTarget::Chosen(path) => path.clone(),
        SaveTarget::Folder(dir) => {
            let (path, reserved) = create_unique_file(dir, stem, extension, MAX_COLLISION_SUFFIX)?;
            drop(reserved);
            path
        }
    };
    if let Err(error) = std::fs::rename(temp_path, &destination) {
        if matches!(target, SaveTarget::Folder(_)) {
            remove_partial_file(&destination);
        }
        return Err(SaveError::WriteFailed(error.to_string()));
    }
    Ok(destination)
}

fn write_target(
    target: &SaveTarget,
    token: &str,
    stem: &str,
    extension: Option<&str>,
    data: &[u8],
) -> Result<PathBuf, SaveError> {
    let temp_path = temp_path_for(target, token)?;
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .and_then(|mut file| file.write_all(data).and_then(|()| file.sync_all()))
        .map_err(|error| SaveError::WriteFailed(error.to_string()))
        .and_then(|()| place_file(&temp_path, target, stem, extension));
    written.inspect_err(|_| remove_partial_file(&temp_path))
}

fn create_unique_file(
    dir: &Path,
    stem: &str,
    extension: Option<&str>,
    max_suffix: u32,
) -> Result<(PathBuf, File), SaveError> {
    for suffix in 0..=max_suffix {
        let suffix = if suffix == 0 {
            String::new()
        } else {
            format!(" ({suffix})")
        };
        let name = match extension {
            Some(extension) => format!("{stem}{suffix}.{extension}"),
            None => format!("{stem}{suffix}"),
        };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(SaveError::WriteFailed(error.to_string())),
        }
    }
    Err(SaveError::NameExhausted)
}

// Default name for the save dialog: sanitized, with the image extension when the page names none.
fn suggested_file_name(filename: &str, mime: &str) -> String {
    let default_stem = if mime.starts_with("image/") {
        DEFAULT_STEM
    } else {
        DEFAULT_FILE_STEM
    };
    let stem = sanitize_stem(filename, default_stem);
    match file_extension(filename).or_else(|| extension_for_mime(mime).map(str::to_owned)) {
        Some(extension) => format!("{stem}.{extension}"),
        None => stem,
    }
}

fn remove_partial_file(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("Zlack: failed to remove partial download: {error}");
        }
    }
}

fn downloads_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf, SaveError> {
    let dir = app_handle
        .path()
        .download_dir()
        .map_err(|_| SaveError::NoDownloadDir)?;
    std::fs::create_dir_all(&dir).map_err(|error| SaveError::WriteFailed(error.to_string()))?;
    Ok(dir)
}

fn notify_saved(app_handle: &tauri::AppHandle, title: &str, target: &Path, fallback: &str) {
    let display_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(fallback)
        .to_string();
    crate::native_notifications::show_local_notification(
        app_handle,
        title.to_string(),
        display_name,
    );
}

/// Derive a safe file stem from a caller-supplied name, dropping any path parts
/// and characters that are illegal on common filesystems. Everything else is
/// kept so the saved file carries the name the user actually sees in Slack.
fn sanitize_stem(filename: &str, default: &str) -> String {
    let raw = Path::new(filename)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c| c == '.' || c == '_' || c == ' ');
    if trimmed.is_empty() {
        default.to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

/// Extension for a general file, taken from the caller-supplied name only.
/// Restricted to short ASCII alphanumerics so a hostile name cannot smuggle in
/// separators; a missing or unusable extension yields `None` (no forced one).
fn file_extension(filename: &str) -> Option<String> {
    let ext = Path::new(filename)
        .extension()
        .and_then(|ext| ext.to_str())?;
    let cleaned: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Pick an extension from the actual bytes first (most reliable), then the
/// response MIME type, then the URL-derived name, defaulting to `png`.
fn image_extension(data: &[u8], mime: &str, filename: &str) -> &'static str {
    sniff_extension(data)
        .or_else(|| extension_for_mime(mime))
        .or_else(|| extension_from_name(filename))
        .unwrap_or("png")
}

fn sniff_extension(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return Some("webp");
    }
    if data.starts_with(b"BM") {
        return Some("bmp");
    }
    if data.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return Some("ico");
    }
    None
}

fn extension_for_mime(mime: &str) -> Option<&'static str> {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" | "image/pjpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" | "image/x-ms-bmp" => Some("bmp"),
        "image/svg+xml" => Some("svg"),
        "image/tiff" => Some("tiff"),
        "image/avif" => Some("avif"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("ico"),
        _ => None,
    }
}

fn extension_from_name(filename: &str) -> Option<&'static str> {
    let ext = Path::new(filename)
        .extension()
        .and_then(|ext| ext.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpg"),
        "gif" => Some("gif"),
        "webp" => Some("webp"),
        "bmp" => Some("bmp"),
        "svg" => Some("svg"),
        "tif" | "tiff" => Some("tiff"),
        "avif" => Some("avif"),
        "ico" => Some("ico"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        let suffix = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let path = std::env::temp_dir().join(format!("zlack-{name}-{suffix}"));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn test_state(max_file_bytes: u64) -> DownloadState {
        DownloadState {
            sessions: Mutex::new(DownloadSessions::default()),
            max_file_bytes,
            last_dir: Mutex::new(None),
        }
    }

    // preload.js treats { kind: "ApprovalDeclined" } as a user cancel and stays
    // silent; any other shape would surface as a "Download failed" toast.
    #[test]
    fn declined_approval_serializes_to_the_kind_the_page_checks() {
        assert_eq!(
            serde_json::to_value(SaveError::ApprovalDeclined).unwrap(),
            serde_json::json!({ "kind": "ApprovalDeclined" })
        );
    }

    #[test]
    fn sniffs_known_image_signatures() {
        assert_eq!(
            sniff_extension(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0]),
            Some("png")
        );
        assert_eq!(sniff_extension(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(sniff_extension(b"GIF89a and more"), Some("gif"));
        let mut webp = Vec::from(&b"RIFF"[..]);
        webp.extend_from_slice(&[0, 0, 0, 0]);
        webp.extend_from_slice(b"WEBPVP8 ");
        assert_eq!(sniff_extension(&webp), Some("webp"));
        assert_eq!(sniff_extension(b"not an image"), None);
    }

    #[test]
    fn extension_prefers_bytes_then_mime_then_name() {
        let png = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        // Real PNG bytes beat a misleading name and empty MIME.
        assert_eq!(image_extension(&png, "", "photo.jpg"), "png");
        // Unknown bytes fall back to MIME.
        assert_eq!(image_extension(b"????unknown", "image/webp", "x"), "webp");
        // Unknown bytes and MIME fall back to the URL name.
        assert_eq!(image_extension(b"????unknown", "", "clip.GIF"), "gif");
        // MIME parameters are ignored.
        assert_eq!(
            image_extension(b"????unknown", "image/png; charset=binary", "x"),
            "png"
        );
        // Nothing usable defaults to png.
        assert_eq!(image_extension(b"????unknown", "", "noext"), "png");
    }

    #[test]
    fn sanitizes_stems_and_falls_back() {
        assert_eq!(sanitize_stem("my photo.png", DEFAULT_STEM), "my photo");
        assert_eq!(sanitize_stem("passwd", DEFAULT_STEM), "passwd");
        assert_eq!(sanitize_stem("", DEFAULT_STEM), DEFAULT_STEM);
        assert_eq!(sanitize_stem("....", DEFAULT_FILE_STEM), DEFAULT_FILE_STEM);
        let sanitized = sanitize_stem("a?b<c>d", DEFAULT_STEM);
        assert!(!sanitized.contains('?') && !sanitized.contains('<') && !sanitized.contains('>'));
        // Characters that are legal on disk stay, so the saved name matches Slack.
        assert_eq!(
            sanitize_stem("Q3 report (final)+v2!.pdf", DEFAULT_FILE_STEM),
            "Q3 report (final)+v2!"
        );
        // Unicode letters (e.g. Korean) are preserved.
        assert_eq!(sanitize_stem("사진.png", DEFAULT_STEM), "사진");
        // Multi-dot names keep the inner dots in the stem.
        assert_eq!(
            sanitize_stem("archive.tar.gz", DEFAULT_FILE_STEM),
            "archive.tar"
        );
    }

    #[test]
    fn file_extension_is_sanitized_or_absent() {
        assert_eq!(file_extension("report.PDF"), Some("pdf".to_string()));
        assert_eq!(file_extension("archive.tar.gz"), Some("gz".to_string()));
        assert_eq!(file_extension("noext"), None);
        assert_eq!(file_extension(""), None);
        // Illegal characters are stripped rather than written to disk.
        assert_eq!(file_extension("evil.p?d"), Some("pd".to_string()));
        // An extension with nothing usable left disappears entirely.
        assert_eq!(file_extension("weird.???"), None);
    }

    #[test]
    fn decode_base64_payload_validates_input() {
        assert!(matches!(
            decode_base64_payload("", 16),
            Err(SaveError::EmptyData)
        ));
        assert!(matches!(
            decode_base64_payload("not base64!!", 1024),
            Err(SaveError::InvalidData)
        ));
        let encoded = base64::engine::general_purpose::STANDARD.encode(b"hello");
        assert_eq!(decode_base64_payload(&encoded, 1024).unwrap(), b"hello");
        assert!(matches!(
            decode_base64_payload(&encoded, 4),
            Err(SaveError::TooLarge)
        ));
    }

    #[test]
    fn decode_base64_payload_accepts_chunks_up_to_the_exact_limit() {
        let engine = base64::engine::general_purpose::STANDARD;
        // 262144 % 3 == 1 -> "==", 262143 % 3 == 0 -> no padding, 262145 % 3 == 2 -> "=".
        for (len, padding) in [
            (FILE_CHUNK_BYTES, 2),
            (FILE_CHUNK_BYTES - 1, 0),
            (FILE_CHUNK_BYTES - 2, 1),
        ] {
            let data = vec![0xA5_u8; len];
            let encoded = engine.encode(&data);
            assert_eq!(
                encoded.bytes().rev().take_while(|&b| b == b'=').count(),
                padding
            );
            assert_eq!(
                decode_base64_payload(&encoded, FILE_CHUNK_BYTES).unwrap(),
                data,
                "{len}-byte chunk must be accepted"
            );
        }

        let over = engine.encode(vec![0xA5_u8; FILE_CHUNK_BYTES + 1]);
        assert!(over.ends_with('=') && !over.ends_with("=="));
        assert!(matches!(
            decode_base64_payload(&over, FILE_CHUNK_BYTES),
            Err(SaveError::TooLarge)
        ));
    }

    #[test]
    fn decode_base64_payload_limit_is_exact_for_every_padding_length() {
        let engine = base64::engine::general_purpose::STANDARD;
        // 3 bytes -> no padding, 4 bytes -> "==", 5 bytes -> "=".
        for len in [3_usize, 4, 5] {
            let data = vec![7_u8; len];
            let encoded = engine.encode(&data);
            assert_eq!(decode_base64_payload(&encoded, len).unwrap(), data);
            assert!(matches!(
                decode_base64_payload(&encoded, len - 1),
                Err(SaveError::TooLarge)
            ));
        }
    }

    fn chosen(dir: &Path, name: &str) -> SaveTarget {
        SaveTarget::Chosen(dir.join(name))
    }

    fn url(value: &str) -> Url {
        Url::parse(value).unwrap()
    }

    #[test]
    fn writing_to_a_chosen_path_replaces_it_exactly() {
        let dir = test_dir("replace");
        std::fs::write(dir.join("img"), b"original").unwrap();
        std::fs::write(dir.join("img.png"), b"untouched").unwrap();

        let target = write_target(&chosen(&dir, "img"), "tok", "img", Some("png"), b"new").unwrap();

        assert_eq!(target, dir.join("img"));
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(std::fs::read(dir.join("img.png")).unwrap(), b"untouched");
        assert!(!dir.join(".zlack-download-tok.part").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writing_to_a_folder_uses_the_next_available_name() {
        let dir = test_dir("collision");
        std::fs::write(dir.join("img.png"), b"original").unwrap();

        let folder = SaveTarget::Folder(dir.clone());
        let target = write_target(&folder, "tok", "img", Some("png"), b"new").unwrap();

        assert_eq!(
            target.file_name().and_then(|name| name.to_str()),
            Some("img (1).png")
        );
        assert_eq!(std::fs::read(dir.join("img.png")).unwrap(), b"original");
        assert_eq!(std::fs::read(target).unwrap(), b"new");
        assert!(!dir.join(".zlack-download-tok.part").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exclusive_file_creation_errors_when_names_are_exhausted() {
        let dir = test_dir("exhausted");
        std::fs::write(dir.join("README"), b"0").unwrap();
        std::fs::write(dir.join("README (1)"), b"1").unwrap();

        let result = create_unique_file(&dir, "README", None, 1);

        assert!(matches!(result, Err(SaveError::NameExhausted)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn suggested_file_name_is_sanitized_and_keeps_image_extensions() {
        assert_eq!(suggested_file_name("report.PDF", ""), "report.pdf");
        assert_eq!(suggested_file_name("a?b.txt", ""), "a_b.txt");
        assert_eq!(suggested_file_name("", ""), DEFAULT_FILE_STEM);
        assert_eq!(suggested_file_name("", "image/png"), "slack-image.png");
        assert_eq!(suggested_file_name("photo", "image/jpeg"), "photo.jpg");
        assert_eq!(suggested_file_name("photo.webp", "image/png"), "photo.webp");
    }

    #[test]
    fn only_https_slack_hops_get_session_cookies() {
        assert!(hop_gets_cookies(&url(
            "https://files.slack.com/files-pri/T1-F1/download/a.json"
        )));
        assert!(hop_gets_cookies(&url("https://slack.com/x")));
        assert!(!hop_gets_cookies(&url(
            "https://slack-files.com/T1-F1/a.json"
        )));
        assert!(!hop_gets_cookies(&url("https://evilslack.com/x")));
        assert!(!hop_gets_cookies(&url("https://slack.com.evil.example/x")));
        assert!(!hop_gets_cookies(&url("http://files.slack.com/x")));
    }

    #[test]
    fn redirects_stay_https_and_are_bounded() {
        let start = url("https://files.slack.com/files-pri/T1-F1/download/a.json");

        let slack = redirect_target(&start, "https://files-origin.slack.com/a.json", 1).unwrap();
        assert!(hop_gets_cookies(&slack));

        let cdn = redirect_target(&start, "https://cdn.example.com/a.json", 1).unwrap();
        assert!(!hop_gets_cookies(&cdn));

        let relative = redirect_target(&start, "/files-pri/T1-F1/a.json", 1).unwrap();
        assert_eq!(
            relative.as_str(),
            "https://files.slack.com/files-pri/T1-F1/a.json"
        );

        assert!(matches!(
            redirect_target(&start, "http://files.slack.com/a.json", 1),
            Err(SaveError::InvalidUrl)
        ));
        assert!(redirect_target(&start, "/a.json", MAX_REDIRECTS).is_ok());
        assert!(matches!(
            redirect_target(&start, "/a.json", MAX_REDIRECTS + 1),
            Err(SaveError::FetchFailed(_))
        ));
    }

    #[test]
    fn chunk_transfer_rejects_out_of_order_data_and_removes_temp_file() {
        let dir = test_dir("chunk-order");
        let state = test_state(MAX_FILE_BYTES);
        let token = state
            .approve("main", "report.pdf", chosen(&dir, "report.pdf"))
            .unwrap();
        let transfer_id = state.begin("main", &token, "report.pdf").unwrap();

        let result = state.write_chunk("main", &transfer_id, 1, "aGVsbG8=");

        assert!(matches!(result, Err(SaveError::ChunkOutOfOrder)));
        assert!(!dir.join(format!(".zlack-download-{token}.part")).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chunk_transfer_writes_in_order_and_replaces_the_chosen_file() {
        let dir = test_dir("chunk-finish");
        std::fs::write(dir.join("report.pdf"), b"existing").unwrap();
        let state = test_state(MAX_FILE_BYTES);
        let token = state
            .approve("main", "report.pdf", chosen(&dir, "report.pdf"))
            .unwrap();
        let transfer_id = state.begin("main", &token, "report.pdf").unwrap();
        state
            .write_chunk("main", &transfer_id, 0, "aGVsbG8g")
            .unwrap();
        state
            .write_chunk("main", &transfer_id, 1, "d29ybGQ=")
            .unwrap();

        let target = state.finish("main", &transfer_id).unwrap();

        assert_eq!(target, dir.join("report.pdf"));
        assert_eq!(std::fs::read(target).unwrap(), b"hello world");
        assert_eq!(state.last_dir(), Some(dir.clone()));
        assert!(!dir.join(format!(".zlack-download-{token}.part")).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chunk_transfer_into_a_folder_finishes_at_a_collision_safe_path() {
        let dir = test_dir("chunk-folder");
        std::fs::write(dir.join("report.pdf"), b"existing").unwrap();
        let state = test_state(MAX_FILE_BYTES);
        let folder = SaveTarget::Folder(dir.clone());
        let token = state.approve("main", "report.pdf", folder).unwrap();
        let transfer_id = state.begin("main", &token, "report.pdf").unwrap();
        state
            .write_chunk("main", &transfer_id, 0, "aGVsbG8=")
            .unwrap();

        let target = state.finish("main", &transfer_id).unwrap();

        assert_eq!(
            target.file_name().and_then(|name| name.to_str()),
            Some("report (1).pdf")
        );
        assert_eq!(std::fs::read(target).unwrap(), b"hello");
        assert_eq!(std::fs::read(dir.join("report.pdf")).unwrap(), b"existing");
        assert!(!dir.join(format!(".zlack-download-{token}.part")).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chunk_transfer_rejects_cumulative_overflow_and_removes_temp_file() {
        let dir = test_dir("chunk-limit");
        let state = test_state(4);
        let token = state
            .approve("main", "report.pdf", chosen(&dir, "report.pdf"))
            .unwrap();
        let transfer_id = state.begin("main", &token, "report.pdf").unwrap();

        let result = state.write_chunk("main", &transfer_id, 0, "aGVsbG8=");

        assert!(matches!(result, Err(SaveError::TooLarge)));
        assert!(!dir.join(format!(".zlack-download-{token}.part")).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancelling_transfer_removes_temp_file() {
        let dir = test_dir("cancel");
        let state = test_state(MAX_FILE_BYTES);
        let token = state
            .approve("main", "report.pdf", chosen(&dir, "report.pdf"))
            .unwrap();
        let transfer_id = state.begin("main", &token, "report.pdf").unwrap();
        let temp_path = dir.join(format!(".zlack-download-{token}.part"));
        assert!(temp_path.exists());

        state.cancel("main", &transfer_id).unwrap();

        assert!(!temp_path.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn approval_is_one_time_and_bound_to_the_requesting_window() {
        let dir = test_dir("approval");
        let state = test_state(MAX_FILE_BYTES);
        let token = state
            .approve("main", "report.pdf", chosen(&dir, "report.pdf"))
            .unwrap();

        assert!(matches!(
            state.begin("other", &token, "report.pdf"),
            Err(SaveError::Unauthorized)
        ));
        assert!(matches!(
            state.begin("main", &token, "other.pdf"),
            Err(SaveError::Unauthorized)
        ));
        let transfer_id = state.begin("main", &token, "report.pdf").unwrap();
        state.cancel("main", &transfer_id).unwrap();
        assert!(matches!(
            state.begin("main", &token, "report.pdf"),
            Err(SaveError::Unauthorized)
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
