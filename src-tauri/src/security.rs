use serde::Serialize;
use url::Url;

#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "message")]
pub(crate) enum OpenExternalUrlError {
    InvalidUrl,
    OpenFailed(String),
}

pub(crate) fn parse_slack_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    let host = url.host_str()?;
    let allowed_host = host == "slack.com" || host.ends_with(".slack.com");
    let credentials_absent = url.username().is_empty() && url.password().is_none();

    (url.scheme() == "https" && allowed_host && credentials_absent).then_some(url)
}

/// Destination for `switch_workspace`: a Slack URL whose `/client/<team>` path
/// belongs to the workspace being switched to. Anything else keeps the current
/// screen, whether the target window already exists or not.
pub(crate) fn workspace_switch_url(team: &str, value: &str) -> Option<Url> {
    let url = parse_slack_url(value)?;
    let mut segments = url.path_segments()?;
    (segments.next() == Some("client") && segments.next() == Some(team)).then_some(url)
}

// Slack team and enterprise IDs: T or E and 8-50 more characters.
pub(crate) fn is_team_id(value: &str) -> bool {
    is_slack_id(value, b"TE")
}

// Channel, private channel and DM IDs: C, G or D and 8-50 more characters.
pub(crate) fn is_conversation_id(value: &str) -> bool {
    is_slack_id(value, b"CGD")
}

/// Slack's documented deep links into a workspace, from "Deep linking into
/// Slack": `slack://open?team=<TEAM_ID>` and
/// `slack://channel?team=<TEAM_ID>&id=<CHANNEL_ID>`. Returns the team and the
/// client URL to switch to, or None for other links and malformed IDs.
pub(crate) fn parse_workspace_link(url: &Url) -> Option<(String, String)> {
    if url.scheme() != "slack" || !matches!(url.path(), "" | "/") {
        return None;
    }
    let kind = url.host_str()?.to_ascii_lowercase();
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let team = param("team").filter(|team| is_team_id(team))?;
    let client_url = match kind.as_str() {
        "open" => format!("https://app.slack.com/client/{team}"),
        "channel" => {
            let channel = param("id").filter(|channel| is_conversation_id(channel))?;
            format!("https://app.slack.com/client/{team}/{channel}")
        }
        _ => return None,
    };
    Some((team, client_url))
}

fn is_slack_id(value: &str, prefixes: &[u8]) -> bool {
    let bytes = value.as_bytes();
    bytes.first().is_some_and(|first| prefixes.contains(first))
        && (9..=51).contains(&bytes.len())
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

pub(crate) fn parse_external_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    let allowed_scheme = matches!(url.scheme(), "http" | "https");
    let credentials_absent = url.username().is_empty() && url.password().is_none();

    (allowed_scheme && credentials_absent).then_some(url)
}

pub(crate) fn parse_auth_redirect(value: &str) -> Option<Url> {
    let url = parse_slack_url(value)?;
    let path = url.path().to_ascii_lowercase();
    (path.starts_with("/signin/")
        || path.starts_with("/workspace-signin/")
        || path.starts_with("/sso/"))
    .then_some(url)
}

// async: runs off the main thread so a slow OS opener never freezes the UI.
#[tauri::command(async)]
pub(crate) fn open_external_url(url: String) -> Result<(), OpenExternalUrlError> {
    let url = parse_external_url(&url).ok_or(OpenExternalUrlError::InvalidUrl)?;
    open::that_detached(url.as_str())
        .map_err(|error| OpenExternalUrlError::OpenFailed(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{
        is_conversation_id, is_team_id, parse_auth_redirect, parse_external_url, parse_slack_url,
        parse_workspace_link, workspace_switch_url,
    };
    use url::Url;

    fn workspace_link(value: &str) -> Option<(String, String)> {
        parse_workspace_link(&Url::parse(value).expect("test URL parses"))
    }

    #[test]
    fn accepts_official_slack_https_urls() {
        let app = parse_slack_url("https://app.slack.com/client/T123");
        let workspace = parse_slack_url("https://example.slack.com/client");

        assert_eq!(
            app.and_then(|url| url.host_str().map(str::to_owned)),
            Some("app.slack.com".to_owned())
        );
        assert_eq!(
            workspace.and_then(|url| url.host_str().map(str::to_owned)),
            Some("example.slack.com".to_owned())
        );
    }

    #[test]
    fn rejects_lookalike_and_non_https_slack_urls() {
        assert!(parse_slack_url("https://evilslack.com/client").is_none());
        assert!(parse_slack_url("http://app.slack.com/client/T123").is_none());
        assert!(parse_slack_url("https://slack.com.evil.example/client").is_none());
    }

    #[test]
    fn external_urls_allow_only_http_and_https() {
        assert!(parse_external_url("https://example.com/docs").is_some());
        assert!(parse_external_url("http://example.com/docs").is_some());
        assert!(parse_external_url("file:///C:/Windows/System32/calc.exe").is_none());
        assert!(parse_external_url("custom-protocol:payload").is_none());
        assert!(parse_external_url("https://user@example.com/docs").is_none());
    }

    #[test]
    fn rejects_urls_with_credentials() {
        assert!(parse_slack_url("https://user:pass@app.slack.com/client").is_none());
        assert!(parse_external_url("https://user:pass@example.com").is_none());
    }

    #[test]
    fn workspace_switch_accepts_only_the_teams_slack_client() {
        for url in [
            "https://app.slack.com/client/T123",
            "https://app.slack.com/client/T123/C456",
            "https://acme.slack.com/client/T123/C456?thread=1",
        ] {
            assert!(workspace_switch_url("T123", url).is_some(), "{url}");
        }

        for url in [
            "https://app.slack.com/client/T999/C456",
            "https://app.slack.com/client/T1234",
            "https://app.slack.com/T123",
            "https://app.slack.com/",
            "http://app.slack.com/client/T123",
            "https://evil.example/client/T123",
            "https://slack.com.evil.example/client/T123",
            "https://user:pass@app.slack.com/client/T123",
            "javascript:location='https://evil.example'//app.slack.com/client/T123",
            "file:///client/T123",
            "not a url",
        ] {
            assert!(workspace_switch_url("T123", url).is_none(), "{url}");
        }
    }

    #[test]
    fn slack_ids_need_their_prefix_and_uppercase_alphanumerics() {
        assert!(is_team_id("T02PXBHER"));
        assert!(is_team_id("E0123456789"));
        assert!(is_conversation_id("C0123456789"));
        assert!(is_conversation_id("D0123ABCDEF"));
        assert!(is_conversation_id("G0123ABCDEF"));

        for value in ["", "T1234567", "t02pxbher", "T02PX/HER", "C0123456789"] {
            assert!(!is_team_id(value), "{value}");
        }
        for value in ["", "C1234567", "c0123456789", "C0123?4567", "T02PXBHER"] {
            assert!(!is_conversation_id(value), "{value}");
        }
        assert!(!is_team_id(&format!("T{}", "A".repeat(51))));
    }

    #[test]
    fn workspace_deep_links_open_the_team_or_channel() {
        assert_eq!(
            workspace_link("slack://channel?team=T02PXBHER&id=C0123456789"),
            Some((
                "T02PXBHER".to_string(),
                "https://app.slack.com/client/T02PXBHER/C0123456789".to_string()
            ))
        );
        assert_eq!(
            workspace_link("slack://open?team=T02PXBHER"),
            Some((
                "T02PXBHER".to_string(),
                "https://app.slack.com/client/T02PXBHER".to_string()
            ))
        );
        assert_eq!(
            workspace_link("SLACK://Channel/?id=D0123ABCDEF&team=E0123456789").map(|(_, url)| url),
            Some("https://app.slack.com/client/E0123456789/D0123ABCDEF".to_string())
        );
        for (link, url) in [
            ("slack://channel?team=T02PXBHER&id=C0123456789", "T02PXBHER"),
            ("slack://open?team=T02PXBHER", "T02PXBHER"),
        ] {
            let (team, client_url) = workspace_link(link).unwrap();
            assert_eq!(team, url);
            assert!(workspace_switch_url(&team, &client_url).is_some(), "{link}");
        }
    }

    #[test]
    fn workspace_deep_links_reject_bad_ids_and_other_links() {
        for link in [
            "slack://channel?team=T02PXBHER",
            "slack://channel?team=T02PXBHER&id=c0123456789",
            "slack://channel?team=T02PXBHER&id=C0123/../x",
            "slack://channel?team=evil.example&id=C0123456789",
            "slack://channel?id=C0123456789",
            "slack://open",
            "slack://open?team=T02PX%2FHER",
            "slack://user?team=T02PXBHER&id=U0123456789",
            "slack://open/extra?team=T02PXBHER",
            "slack://T02PXBHER/magic-login/token",
            "https://app.slack.com/client/T02PXBHER",
        ] {
            assert!(workspace_link(link).is_none(), "{link}");
        }
    }

    #[test]
    fn auth_redirects_require_credential_free_https() {
        assert!(parse_auth_redirect("https://acme.slack.com/sso/saml/start").is_some());
        assert!(
            parse_auth_redirect("https://slack.com/workspace-signin/oauth/google/start").is_some()
        );
        assert!(parse_auth_redirect("http://acme.slack.com/sso/saml/start").is_none());
        assert!(parse_auth_redirect("https://user@acme.slack.com/sso/saml/start").is_none());
        assert!(parse_auth_redirect("https://id.example.com/saml/start").is_none());
        assert!(parse_auth_redirect("https://acme.slack.com/client/T123").is_none());
        assert!(parse_auth_redirect("custom-protocol:payload").is_none());
    }
}
