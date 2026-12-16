// Bookkeeping for Slack workspace windows: which teams have a live window,
// which one is shown, their unread badges, and which window to close when too
// many are loaded.
//
// Warm-window policy:
// - At most MAX_LOADED_WORKSPACES windows stay loaded. Each hidden window is a
//   full Slack client, so the budget stays at two until hidden-window memory,
//   CPU and notification delay are measured.
// - The window Zlack started with (MAIN_LABEL) is never evicted: it is the
//   workspace Slack opened at launch, and the app falls back to it everywhere.
// - Beyond that, the window the user opened least recently is closed. Badge
//   updates arrive every few seconds from every window and do not count as use.
// - An evicted team keeps its button and its last known badge, marked as not
//   loaded. A known mention or unread stays (and stays in the tray), because
//   nothing in Zlack could have read it; otherwise the badge is "unknown", so an
//   unwatched workspace never looks read.

use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};

pub(crate) const MAX_LOADED_WORKSPACES: usize = 2;
pub(crate) const MAIN_LABEL: &str = "main";

#[derive(Clone, Default)]
pub(crate) struct BadgeInfo {
    pub(crate) state: String,
    pub(crate) title: String,
}

#[derive(Clone, Default)]
pub(crate) struct WorkspaceMeta {
    pub(crate) name: String,
    pub(crate) icon_image: String,
    pub(crate) icon_text: String,
    pub(crate) icon_color: String,
}

#[derive(Serialize)]
pub(crate) struct WorkspaceButtonInfo {
    pub(crate) team: String,
    pub(crate) active: bool,
    pub(crate) loaded: bool,
    pub(crate) badge: String,
    pub(crate) name: Option<String>,
    pub(crate) icon_image: Option<String>,
    pub(crate) icon_text: Option<String>,
    pub(crate) icon_color: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct WorkspaceStatus {
    pub(crate) active: Option<String>,
    pub(crate) workspaces: Vec<WorkspaceButtonInfo>,
}

#[derive(Default)]
pub(crate) struct WorkspaceState {
    pub(crate) active_label: String,
    pub(crate) active_title: String,
    pub(crate) label_by_team: HashMap<String, String>,
    pub(crate) team_by_label: HashMap<String, String>,
    pub(crate) badges: HashMap<String, BadgeInfo>,
    pub(crate) meta_by_team: HashMap<String, WorkspaceMeta>,
    // Least recently opened first.
    pub(crate) loaded_labels: VecDeque<String>,
    pub(crate) closing_labels: HashSet<String>,
    // Teams whose window was evicted, in eviction order.
    pub(crate) evicted_teams: Vec<String>,
}

impl WorkspaceState {
    pub(crate) fn active_label_or_main(&self) -> &str {
        if self.active_label.is_empty() {
            MAIN_LABEL
        } else {
            &self.active_label
        }
    }
}

pub(crate) fn trimmed_non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

pub(crate) fn touch_loaded_label(state: &mut WorkspaceState, label: &str) {
    state.loaded_labels.retain(|existing| existing != label);
    state.loaded_labels.push_back(label.to_string());
}

pub(crate) fn note_loaded_label(state: &mut WorkspaceState, label: &str) {
    if !state.loaded_labels.iter().any(|existing| existing == label) {
        state.loaded_labels.push_back(label.to_string());
    }
}

pub(crate) fn set_label_team(state: &mut WorkspaceState, label: &str, team: &str) {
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
    state.evicted_teams.retain(|evicted| evicted != team);
}

pub(crate) fn forget_workspace_label(state: &mut WorkspaceState, label: &str) {
    state.loaded_labels.retain(|existing| existing != label);
    state.closing_labels.remove(label);
    if let Some(team) = state.team_by_label.remove(label) {
        state.label_by_team.remove(&team);
        state.badges.remove(&team);
    }
    state.badges.remove(label);
}

pub(crate) fn take_eviction_victims(state: &mut WorkspaceState) -> Vec<String> {
    let active_label = state.active_label_or_main().to_string();
    let mut labels = Vec::new();
    while state.loaded_labels.len() > MAX_LOADED_WORKSPACES {
        let Some(pos) = state
            .loaded_labels
            .iter()
            .position(|label| label != &active_label && label != MAIN_LABEL)
        else {
            break;
        };
        let Some(label) = state.loaded_labels.remove(pos) else {
            break;
        };
        state.closing_labels.insert(label.clone());
        if let Some(team) = state.team_by_label.remove(&label) {
            state.label_by_team.remove(&team);
            state.evicted_teams.retain(|evicted| evicted != &team);
            state.evicted_teams.push(team);
        }
        state.badges.remove(&label);
        labels.push(label);
    }
    labels
}

pub(crate) fn aggregate_badge(state: &WorkspaceState) -> (String, String) {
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

fn button_info(
    state: &WorkspaceState,
    team: String,
    active: bool,
    loaded: bool,
    badge: String,
) -> WorkspaceButtonInfo {
    let meta = state.meta_by_team.get(&team).cloned().unwrap_or_default();
    WorkspaceButtonInfo {
        team,
        active,
        loaded,
        badge,
        name: trimmed_non_empty(Some(meta.name)),
        icon_image: trimmed_non_empty(Some(meta.icon_image)),
        icon_text: trimmed_non_empty(Some(meta.icon_text)),
        icon_color: trimmed_non_empty(Some(meta.icon_color)),
    }
}

pub(crate) fn workspace_status(
    state: &WorkspaceState,
    window_exists: impl Fn(&str) -> bool,
) -> WorkspaceStatus {
    let active_label = state.active_label_or_main();
    let active = state.team_by_label.get(active_label).cloned();

    let mut seen = HashSet::new();
    let mut workspaces = Vec::new();
    for loaded_label in state.loaded_labels.iter() {
        if state.closing_labels.contains(loaded_label) || !window_exists(loaded_label) {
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
        let is_active = active.as_ref() == Some(&team) || loaded_label == active_label;
        workspaces.push(button_info(state, team, is_active, true, badge));
    }

    for team in &state.evicted_teams {
        if !seen.insert(team.clone()) {
            continue;
        }
        let badge = match state.badges.get(team).map(|badge| badge.state.as_str()) {
            Some(known @ ("mention" | "unread")) => known.to_string(),
            _ => "unknown".to_string(),
        };
        workspaces.push(button_info(state, team.clone(), false, false, badge));
    }

    WorkspaceStatus { active, workspaces }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn badge(state: &str) -> BadgeInfo {
        BadgeInfo {
            state: state.to_string(),
            title: String::new(),
        }
    }

    // Zlack started on team A (main), warmed team B, then the user opened C.
    fn third_workspace_opened() -> WorkspaceState {
        let mut state = WorkspaceState::default();
        set_label_team(&mut state, MAIN_LABEL, "TA");
        touch_loaded_label(&mut state, MAIN_LABEL);
        state.active_label = MAIN_LABEL.to_string();
        set_label_team(&mut state, "workspace-TB", "TB");
        touch_loaded_label(&mut state, "workspace-TB");
        state.badges.insert("TA".into(), badge("mention"));
        state.badges.insert("TB".into(), badge("unread"));

        set_label_team(&mut state, "workspace-TC", "TC");
        touch_loaded_label(&mut state, "workspace-TC");
        state.active_label = "workspace-TC".to_string();
        state
    }

    #[test]
    fn opening_a_third_workspace_keeps_the_startup_window() {
        let mut state = third_workspace_opened();

        assert_eq!(take_eviction_victims(&mut state), vec!["workspace-TB"]);
        assert_eq!(state.loaded_labels, [MAIN_LABEL, "workspace-TC"]);
        assert_eq!(state.evicted_teams, ["TB"]);
    }

    #[test]
    fn badge_updates_do_not_reorder_eviction() {
        let mut state = third_workspace_opened();
        note_loaded_label(&mut state, MAIN_LABEL);
        note_loaded_label(&mut state, "workspace-TB");
        state.active_label = MAIN_LABEL.to_string();

        assert_eq!(take_eviction_victims(&mut state), vec!["workspace-TB"]);
    }

    #[test]
    fn evicted_workspace_keeps_button_and_known_badge() {
        let mut state = third_workspace_opened();
        take_eviction_victims(&mut state);
        state.closing_labels.clear();

        let status = workspace_status(&state, |_| true);
        let teams: Vec<_> = status
            .workspaces
            .iter()
            .map(|info| (info.team.as_str(), info.loaded, info.badge.as_str()))
            .collect();
        assert_eq!(
            teams,
            [
                ("TA", true, "mention"),
                ("TC", true, "none"),
                ("TB", false, "unread")
            ]
        );
        assert_eq!(status.active.as_deref(), Some("TC"));
        assert_eq!(aggregate_badge(&state).0, "mention");
    }

    #[test]
    fn evicted_workspace_without_unread_is_unknown_not_read() {
        let mut state = third_workspace_opened();
        state.badges.insert("TB".into(), badge("none"));
        take_eviction_victims(&mut state);

        let status = workspace_status(&state, |_| true);
        let evicted = status
            .workspaces
            .iter()
            .find(|info| info.team == "TB")
            .unwrap();
        assert!(!evicted.loaded);
        assert_eq!(evicted.badge, "unknown");
    }

    #[test]
    fn reopening_an_evicted_workspace_loads_it_again() {
        let mut state = third_workspace_opened();
        take_eviction_victims(&mut state);
        state.closing_labels.clear();

        set_label_team(&mut state, "workspace-TB", "TB");
        touch_loaded_label(&mut state, "workspace-TB");
        state.active_label = "workspace-TB".to_string();

        assert!(state.evicted_teams.is_empty());
        assert_eq!(take_eviction_victims(&mut state), vec!["workspace-TC"]);
        assert_eq!(state.evicted_teams, ["TC"]);
        let status = workspace_status(&state, |_| true);
        let tb = status
            .workspaces
            .iter()
            .find(|info| info.team == "TB")
            .unwrap();
        assert!(tb.loaded && tb.active);
    }

    #[test]
    fn two_workspaces_fit_the_budget() {
        let mut state = WorkspaceState::default();
        set_label_team(&mut state, MAIN_LABEL, "TA");
        touch_loaded_label(&mut state, MAIN_LABEL);
        set_label_team(&mut state, "workspace-TB", "TB");
        touch_loaded_label(&mut state, "workspace-TB");

        assert!(take_eviction_victims(&mut state).is_empty());
    }
}
