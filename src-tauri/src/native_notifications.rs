use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, VecDeque},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

use crate::notifications::{activate_native_notification, NotificationActivation};

#[cfg(all(unix, not(target_os = "macos")))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod toast;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(all(unix, not(target_os = "macos")))]
use linux as backend;
#[cfg(target_os = "macos")]
use macos as backend;
#[cfg(target_os = "windows")]
use windows as backend;

struct PendingNativeNotification {
    app_handle: tauri::AppHandle,
    origin_label: String,
    activation: NotificationActivation,
    created_at: Instant,
}

const PENDING_RETENTION: Duration = Duration::from_secs(10 * 60);
// A notification can sit in the OS notification center (Windows Action
// Center, macOS Notification Center) long after PENDING_RETENTION, for example
// through a meeting. Its click then opens the conversation from this list.
const MAX_LATE_CLICK_TARGETS: usize = 256;
type CleanupSchedule = Reverse<(Instant, String, Instant)>;

fn pending_notifications() -> &'static Mutex<HashMap<String, PendingNativeNotification>> {
    static PENDING: OnceLock<Mutex<HashMap<String, PendingNativeNotification>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Click targets of expired notifications, oldest first, at most `capacity`.
struct LateClickTargets<T> {
    capacity: usize,
    entries: VecDeque<(String, T)>,
}

impl<T> LateClickTargets<T> {
    const fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::new(),
        }
    }

    fn keep(&mut self, notification_id: String, target: T) {
        self.remove(&notification_id);
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back((notification_id, target));
    }

    fn remove(&mut self, notification_id: &str) -> Option<T> {
        let index = self
            .entries
            .iter()
            .position(|(id, _)| id == notification_id)?;
        self.entries.remove(index).map(|(_, target)| target)
    }
}

fn late_click_targets() -> &'static Mutex<LateClickTargets<PendingNativeNotification>> {
    static TARGETS: Mutex<LateClickTargets<PendingNativeNotification>> =
        Mutex::new(LateClickTargets::new(MAX_LATE_CLICK_TARGETS));
    &TARGETS
}

// Called with the pending lock held; the late-click lock is always taken after it.
fn keep_for_late_click(notification_id: String, mut pending: PendingNativeNotification) {
    pending.activation = pending.activation.into_late_click_target();
    late_click_targets()
        .lock()
        .unwrap()
        .keep(notification_id, pending);
}

fn cleanup_sender() -> &'static Sender<CleanupSchedule> {
    static CLEANUP_SENDER: OnceLock<Sender<CleanupSchedule>> = OnceLock::new();
    CLEANUP_SENDER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("zlack-notification-cleanup".to_string())
            .spawn(move || cleanup_pending_notifications(receiver))
            .expect("notification cleanup worker starts");
        sender
    })
}

fn cleanup_pending_notifications(receiver: Receiver<CleanupSchedule>) {
    let mut deadlines: BinaryHeap<CleanupSchedule> = BinaryHeap::new();
    loop {
        let received = match deadlines.peek() {
            Some(Reverse((deadline, _, _))) => {
                receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            }
            None => match receiver.recv() {
                Ok(schedule) => {
                    deadlines.push(schedule);
                    continue;
                }
                Err(_) => return,
            },
        };

        match received {
            Ok(schedule) => deadlines.push(schedule),
            Err(RecvTimeoutError::Timeout) => remove_due_notifications(&mut deadlines),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn remove_due_notifications(deadlines: &mut BinaryHeap<CleanupSchedule>) {
    let now = Instant::now();
    while let Some(Reverse((deadline, notification_id, created_at))) = deadlines.peek() {
        if *deadline > now {
            break;
        }
        let notification_id = notification_id.clone();
        let created_at = *created_at;
        deadlines.pop();

        let mut notifications = pending_notifications().lock().unwrap();
        if notifications
            .get(&notification_id)
            .is_some_and(|pending| pending.created_at == created_at)
        {
            if let Some(pending) = notifications.remove(&notification_id) {
                keep_for_late_click(notification_id, pending);
            }
        }
    }
}

fn remove_expired_notifications(notifications: &mut HashMap<String, PendingNativeNotification>) {
    let expired: Vec<String> = notifications
        .iter()
        .filter(|(_, pending)| pending.created_at.elapsed() >= PENDING_RETENTION)
        .map(|(notification_id, _)| notification_id.clone())
        .collect();
    for notification_id in expired {
        if let Some(pending) = notifications.remove(&notification_id) {
            keep_for_late_click(notification_id, pending);
        }
    }
}

fn register_pending_notification(
    app_handle: tauri::AppHandle,
    origin_label: String,
    activation: NotificationActivation,
) -> String {
    let notification_id = activation.notification_id().to_string();
    let created_at = Instant::now();
    let mut notifications = pending_notifications().lock().unwrap();
    remove_expired_notifications(&mut notifications);
    notifications.insert(
        notification_id.clone(),
        PendingNativeNotification {
            app_handle,
            origin_label,
            activation,
            created_at,
        },
    );
    drop(notifications);

    if let Err(error) = cleanup_sender().send(Reverse((
        created_at + PENDING_RETENTION,
        notification_id.clone(),
        created_at,
    ))) {
        eprintln!("Zlack: Failed to schedule notification cleanup: {error}");
    }
    notification_id
}

pub(super) fn remove_pending_notification(notification_id: &str) {
    pending_notifications()
        .lock()
        .unwrap()
        .remove(notification_id);
    late_click_targets().lock().unwrap().remove(notification_id);
}

pub(super) fn dispatch_pending_notification(notification_id: &str) {
    let pending = {
        let mut notifications = pending_notifications().lock().unwrap();
        remove_expired_notifications(&mut notifications);
        notifications.remove(notification_id)
    }
    .or_else(|| late_click_targets().lock().unwrap().remove(notification_id));
    if let Some(pending) = pending {
        dispatch_activation(pending.app_handle, pending.origin_label, pending.activation);
    }
}

fn dispatch_activation(
    app_handle: tauri::AppHandle,
    origin_label: String,
    activation: NotificationActivation,
) {
    let dispatcher = app_handle.clone();
    if let Err(error) = dispatcher.run_on_main_thread(move || {
        activate_native_notification(&app_handle, &origin_label, activation);
    }) {
        eprintln!("Zlack: Failed to dispatch notification activation: {error}");
    }
}

fn claimed_activations() -> &'static Mutex<toast::ClaimedActivations> {
    static CLAIMED: Mutex<toast::ClaimedActivations> = Mutex::new(toast::ClaimedActivations::new());
    &CLAIMED
}

pub(super) fn claim_activation(notification_id: &str) -> bool {
    claimed_activations().lock().unwrap().claim(notification_id)
}

/// Handles a slack:// link launched by a toast click. Returns true when the
/// link needs nothing more: its notification was opened now, through the
/// window that showed it, or already by the toast's own click handler. Links
/// from other sources, or from toasts this run no longer knows (expired, or
/// shown before a restart), return false and open their conversation by URL,
/// or only bring Zlack forward when the link names no team.
pub(crate) fn handle_notification_link(url: &url::Url) -> bool {
    let Some(notification_id) = toast::link_notification_id(url) else {
        return false;
    };
    if !claim_activation(&notification_id) {
        return true;
    }
    let pending = pending_notifications()
        .lock()
        .unwrap()
        .contains_key(&notification_id);
    if pending {
        dispatch_pending_notification(&notification_id);
    }
    pending
}

#[tauri::command]
pub(crate) fn update_notification_context(
    notification_id: String,
    team_id: Option<String>,
    channel_id: Option<String>,
) {
    let mut notifications = pending_notifications().lock().unwrap();
    remove_expired_notifications(&mut notifications);
    if let Some(pending) = notifications.get_mut(&notification_id) {
        pending.activation.update_context(team_id, channel_id);
    }
}

#[tauri::command]
pub(crate) fn notify(
    window: tauri::WebviewWindow,
    app_handle: tauri::AppHandle,
    notification_id: String,
    title: String,
    body: String,
    team_id: Option<String>,
    channel_id: Option<String>,
) {
    let launch = toast::launch_link(&notification_id, team_id.as_deref(), channel_id.as_deref());
    let activation = NotificationActivation::new(notification_id, team_id, channel_id);
    let notification_id =
        register_pending_notification(app_handle.clone(), window.label().to_string(), activation);
    backend::show(&app_handle, notification_id, title, body, launch);
}

/// Show a fire-and-forget local toast (for example "Image saved") that reuses
/// the platform notification backend. Its id is never registered for
/// activation, so clicking the toast is a harmless no-op.
pub(crate) fn show_local_notification(app_handle: &tauri::AppHandle, title: String, body: String) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let notification_id = format!("zlack-local-{}", COUNTER.fetch_add(1, Ordering::Relaxed));
    backend::show(app_handle, notification_id, title, body, None);
}

#[cfg(test)]
mod tests {
    use super::LateClickTargets;

    #[test]
    fn late_click_targets_are_taken_once() {
        let mut targets = LateClickTargets::new(4);
        targets.keep("a".to_string(), 1);

        assert_eq!(targets.remove("a"), Some(1));
        assert_eq!(targets.remove("a"), None);
        assert_eq!(targets.remove("missing"), None);
    }

    #[test]
    fn late_click_targets_drop_the_oldest_beyond_capacity() {
        let mut targets = LateClickTargets::new(2);
        targets.keep("a".to_string(), 1);
        targets.keep("b".to_string(), 2);
        targets.keep("a".to_string(), 3);
        targets.keep("c".to_string(), 4);

        assert_eq!(targets.remove("b"), None);
        assert_eq!(targets.remove("a"), Some(3));
        assert_eq!(targets.remove("c"), Some(4));
    }
}
