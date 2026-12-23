//! The editor area in the journey probe (F-03a's probe, extended by hardening batch B; ADR
//! 0950): each group's tabs in reading order, which group has focus, the pinned tabs, and
//! whether every view of the active file shows the owner's text. Read on the probe's tick
//! only (with `IRIDIS_JOURNEY_STATE` set); nothing here runs otherwise.

use gpui_kit::App;

use super::Editors;

impl Editors {
    /// The groups as the probe reports them.
    pub fn journey_groups(&self, cx: &App) -> serde_json::Value {
        let path_of = |doc| {
            self.tabs
                .iter()
                .find(|t| t.doc == doc)
                .map(|t| t.path.to_string_lossy().into_owned())
        };
        let groups: Vec<serde_json::Value> = self
            .groups
            .layout
            .leaves()
            .into_iter()
            .filter_map(|id| self.groups.list.iter().find(|g| g.id == id))
            .map(|g| {
                let tabs: Vec<serde_json::Value> = g
                    .tabs
                    .iter()
                    .map(|t| serde_json::json!({ "path": path_of(t.doc), "pinned": t.pinned }))
                    .collect();
                serde_json::json!({
                    "focused": g.id == self.groups.focused,
                    "active": g.active,
                    "tabs": tabs,
                })
            })
            .collect();
        let in_sync = self.active().map(|t| {
            let (same, views) = self.perf_views_in_sync(&t.path, cx);
            serde_json::json!({ "same": same, "views": views })
        });
        serde_json::json!({ "list": groups, "active_views": in_sync })
    }
}

/// Rows of the active file the blame summary looks at.
const BLAME_ROWS: usize = 4000;

impl Editors {
    /// The active file's blame as a user reads it: shown or not, how many of its rows show
    /// a commit and how many "Not Committed Yet", and the commits' first lines (distinct, in
    /// row order). Behaviour only: nothing about how the column is drawn.
    pub fn journey_blame(&self) -> Option<serde_json::Value> {
        let t = self.active()?;
        if !self.blame_shown(&t.path) {
            return Some(serde_json::json!({ "shown": false }));
        }
        let lines = self
            .store
            .get(t.doc)
            .map_or(0, |d| d.rope().len_lines(ide_doc::ropey::LineType::LF))
            .min(BLAME_ROWS);
        let (mut committed, mut uncommitted) = (0usize, 0usize);
        let mut summaries: Vec<String> = Vec::new();
        for row in 0..lines {
            match self.blame_commit_at(&t.path, row) {
                Some(c) if !c.id.bytes().all(|b| b == b'0') => {
                    committed += 1;
                    if !summaries.contains(&c.summary) && summaries.len() < 16 {
                        summaries.push(c.summary);
                    }
                }
                _ => uncommitted += 1,
            }
        }
        Some(serde_json::json!({
            "shown": true,
            "committed": committed,
            "uncommitted": uncommitted,
            "summaries": summaries,
        }))
    }
}
