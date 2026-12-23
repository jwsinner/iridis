//! The supervision graph in the journey probe (hardening batch B; ADR 0950): what a user
//! can tell from the graph without reading pixels: how many nodes it has, which one is
//! selected, the search and how many nodes it lights, the filters set, and the labels of
//! the lit nodes. Behaviour only: nothing about the details pane, the links overlay or how
//! cards are drawn. Read on the probe's tick only.

use super::GraphView;

/// Lit labels reported at most.
const LIT_LABELS: usize = 24;

impl GraphView {
    /// See the module docs.
    pub fn journey_json(&self) -> serde_json::Value {
        let label = |i: u32| {
            self.model
                .nodes
                .get(i as usize)
                .map(|n| n.label.to_string())
        };
        let lit: Vec<String> = self
            .lit
            .iter()
            .enumerate()
            .filter(|(_, on)| **on)
            .filter_map(|(i, _)| label(i as u32))
            .take(LIT_LABELS)
            .collect();
        serde_json::json!({
            "nodes": self.model.nodes.len(),
            "selected": self.sel.and_then(label),
            "query": self.query,
            "lit_count": self.lit_count,
            "dimmed": self.any_dim,
            "filters": self.filter.count(),
            "kind_filter": format!("{:?}", self.filter.kind),
            "lit": lit,
            "focused": self.view.focus.is_some(),
        })
    }
}
