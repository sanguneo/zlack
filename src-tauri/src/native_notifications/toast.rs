//! Platform-free pieces of the Windows toast: its XML, the slack:// link a
//! click in the notification center launches, and the bookkeeping that keeps
//! a banner click and that link from opening the conversation twice.

use std::collections::VecDeque;

use url::Url;

use crate::security::{is_conversation_id, is_team_id};

/// Query parameter naming the notification a toast's slack:// link came from.
/// #22's slack://channel and slack://open parsing ignores it, so a link that
/// launches Zlack still opens its conversation.
const NOTIFICATION_PARAM: &str = "zlack_notification";
const MAX_CLAIMED_ACTIVATIONS: usize = 256;

/// The link Windows opens by protocol activation when the toast is clicked,
/// including from the notification center after its banner is gone:
/// `slack://channel?team=..&id=..` with a conversation, `slack://open?team=..`
/// with only a team.
///
/// Slack's team and channel usually arrive after the toast is shown (the
/// preload learns them from telemetry and sends them later through
/// update_notification_context), so a toast without a valid team still links
/// to its notification as `slack://open?zlack_notification=..`; the click then
/// opens the notification with whatever context it has by then. Only a toast
/// with neither has no link and relies on its in-process click handler.
pub(super) fn launch_link(
    notification_id: &str,
    team_id: Option<&str>,
    channel_id: Option<&str>,
) -> Option<String> {
    let notification_id = Some(notification_id).filter(|id| is_link_notification_id(id));
    let Some(team_id) = team_id.filter(|team_id| is_team_id(team_id)) else {
        return notification_id.map(|id| format!("slack://open?{NOTIFICATION_PARAM}={id}"));
    };
    let mut link = match channel_id.filter(|channel_id| is_conversation_id(channel_id)) {
        Some(channel_id) => format!("slack://channel?team={team_id}&id={channel_id}"),
        None => format!("slack://open?team={team_id}"),
    };
    if let Some(notification_id) = notification_id {
        link.push_str(&format!("&{NOTIFICATION_PARAM}={notification_id}"));
    }
    Some(link)
}

/// The notification a toast's slack:// link names, if any.
pub(super) fn link_notification_id(url: &Url) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == NOTIFICATION_PARAM)
        .map(|(_, value)| value.into_owned())
        .filter(|notification_id| is_link_notification_id(notification_id))
}

// The preload creates UUIDs (or zlack-<base36>-<n>); anything else stays out
// of the link rather than being escaped into it.
fn is_link_notification_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(super) fn toast_xml(title: &str, body: &str, launch: Option<&str>) -> String {
    let activation = launch
        .map(|launch| {
            format!(
                r#" launch="{}" activationType="protocol""#,
                escape_xml(launch)
            )
        })
        .unwrap_or_default();
    format!(
        r#"<toast duration="short"{activation}><visual><binding template="ToastGeneric"><text id="1">{}</text><text id="2">{}</text></binding></visual><audio src="ms-winsoundevent:Notification.SMS"/></toast>"#,
        escape_xml(title),
        escape_xml(body)
    )
}

fn escape_xml(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            // XML 1.0 forbids other control characters; LoadXml would reject the toast.
            '\t' | '\n' | '\r' => escaped.push(character),
            character if character.is_control() => {}
            character => escaped.push(character),
        }
    }
    escaped
}

/// Notifications whose click was already handled. A banner click can reach
/// Zlack both through the toast's Activated event and through its protocol
/// link; whichever comes first claims the notification and the other is
/// dropped.
pub(super) struct ClaimedActivations {
    ids: VecDeque<String>,
}

impl ClaimedActivations {
    pub(super) const fn new() -> Self {
        Self {
            ids: VecDeque::new(),
        }
    }

    /// True the first time `notification_id` is claimed.
    pub(super) fn claim(&mut self, notification_id: &str) -> bool {
        if self.ids.iter().any(|id| id == notification_id) {
            return false;
        }
        if self.ids.len() >= MAX_CLAIMED_ACTIVATIONS {
            self.ids.pop_front();
        }
        self.ids.push_back(notification_id.to_string());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{launch_link, link_notification_id, toast_xml, ClaimedActivations};
    use crate::security::parse_workspace_link;
    use url::Url;

    const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    #[test]
    fn links_to_the_channel_or_the_team_with_valid_ids_only() {
        assert_eq!(
            launch_link(ID, Some("T02PXBHER"), Some("C0123456789")).as_deref(),
            Some(
                "slack://channel?team=T02PXBHER&id=C0123456789&zlack_notification=0f8fad5b-d9cb-469f-a165-70867728950e"
            )
        );
        assert_eq!(
            launch_link(ID, Some("T02PXBHER"), Some("C01/../x")).as_deref(),
            Some("slack://open?team=T02PXBHER&zlack_notification=0f8fad5b-d9cb-469f-a165-70867728950e")
        );
        assert_eq!(
            launch_link("bad id&x=1", Some("E0123456789"), Some("D0123ABCDEF")).as_deref(),
            Some("slack://channel?team=E0123456789&id=D0123ABCDEF")
        );
        for team in [
            None,
            Some("unknown"),
            Some("evil.example"),
            Some("t02pxbher"),
        ] {
            assert_eq!(
                launch_link("bad id&x=1", team, Some("C0123456789")),
                None,
                "{team:?}"
            );
        }
    }

    // The preload shows the toast before Slack's telemetry names its team and
    // passes "unknown"; the toast must still link to its notification.
    #[test]
    fn links_to_the_notification_while_its_team_is_unknown() {
        for team in [None, Some("unknown"), Some("evil.example")] {
            let link = launch_link(ID, team, Some("unknown")).unwrap();
            assert_eq!(
                link, "slack://open?zlack_notification=0f8fad5b-d9cb-469f-a165-70867728950e",
                "{team:?}"
            );
            let url = Url::parse(&link).unwrap();
            assert_eq!(parse_workspace_link(&url), None);
            assert_eq!(link_notification_id(&url).as_deref(), Some(ID));
        }

        let xml = toast_xml(
            "title",
            "body",
            launch_link(ID, Some("unknown"), None).as_deref(),
        );
        assert!(xml.starts_with(
            r#"<toast duration="short" launch="slack://open?zlack_notification=0f8fad5b-d9cb-469f-a165-70867728950e" activationType="protocol">"#
        ));
    }

    #[test]
    fn launch_links_open_through_the_slack_deep_link_path() {
        let link = launch_link(ID, Some("T02PXBHER"), Some("D0123ABCDEF")).unwrap();
        let url = Url::parse(&link).unwrap();

        assert_eq!(
            parse_workspace_link(&url).map(|(_, client_url)| client_url),
            Some("https://app.slack.com/client/T02PXBHER/D0123ABCDEF".to_string())
        );
        assert_eq!(link_notification_id(&url).as_deref(), Some(ID));
    }

    #[test]
    fn ignores_missing_or_malformed_link_notification_ids() {
        for link in [
            "slack://channel?team=T02PXBHER&id=C0123456789",
            "slack://channel?team=T02PXBHER&id=C0123456789&zlack_notification=",
            "slack://channel?team=T02PXBHER&id=C0123456789&zlack_notification=a%26b",
        ] {
            assert_eq!(
                link_notification_id(&Url::parse(link).unwrap()),
                None,
                "{link}"
            );
        }
    }

    #[test]
    fn protocol_toast_escapes_its_launch_link_and_text() {
        let link = launch_link(ID, Some("T02PXBHER"), Some("C0123456789")).unwrap();
        let xml = toast_xml("A & <B>", "say \"hi\" it's\u{0007} me", Some(&link));

        assert!(xml.starts_with(
            r#"<toast duration="short" launch="slack://channel?team=T02PXBHER&amp;id=C0123456789&amp;zlack_notification=0f8fad5b-d9cb-469f-a165-70867728950e" activationType="protocol">"#
        ));
        assert!(xml.contains(r#"<text id="1">A &amp; &lt;B&gt;</text>"#));
        assert!(xml.contains(r#"<text id="2">say &quot;hi&quot; it&apos;s me</text>"#));
    }

    #[test]
    fn toast_without_a_link_keeps_the_default_activation() {
        let xml = toast_xml("title", "body", None);

        assert!(xml.starts_with(r#"<toast duration="short">"#));
        assert!(!xml.contains("launch="));
        assert!(!xml.contains("activationType"));
    }

    #[test]
    fn each_notification_is_claimed_once() {
        let mut claimed = ClaimedActivations::new();

        assert!(claimed.claim("a"));
        assert!(!claimed.claim("a"));
        assert!(claimed.claim("b"));
    }
}
