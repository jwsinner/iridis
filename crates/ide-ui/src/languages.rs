//! Language registration and file-extension mapping for the editor.

use std::path::Path;

use gpui_kit::component::highlighter::{GrammarConfig, LanguageRegistry};

/// Register languages gpui-component doesn't ship: HEEx (for `.heex` files and for the `~H`
/// sigil, which tree-sitter-elixir's injections query names `heex`).
pub fn register() {
    LanguageRegistry::singleton().register(
        "heex",
        &GrammarConfig::new(
            "heex",
            tree_sitter_heex::LANGUAGE.into(),
            vec![],
            tree_sitter_heex::HIGHLIGHTS_QUERY,
            tree_sitter_heex::INJECTIONS_QUERY,
            "",
        ),
    );
}

/// An editor language: the highlighter's name and the status-bar label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang {
    /// Name in the highlighter registry.
    pub id: &'static str,
    /// Display name.
    pub label: &'static str,
}

impl Lang {
    /// Elixir source (parsed by ide-index for highlighting, folds and the outline).
    pub fn is_elixir(&self) -> bool {
        self.id == "elixir"
    }

    /// A HEEx template (`.heex`).
    pub fn is_heex(&self) -> bool {
        self.id == "heex"
    }
}

const ELIXIR: Lang = Lang {
    id: "elixir",
    label: "Elixir",
};
const HEEX: Lang = Lang {
    id: "heex",
    label: "HEEx",
};
const JSON: Lang = Lang {
    id: "json",
    label: "JSON",
};
const PLAIN: Lang = Lang {
    id: "text",
    label: "Plain Text",
};

/// The language for a file path.
pub fn for_path(path: &Path) -> Lang {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext.to_ascii_lowercase().as_str() {
        "ex" | "exs" => ELIXIR,
        "heex" | "leex" | "sface" => HEEX,
        "json" => JSON,
        _ => match path.file_name().and_then(|n| n.to_str()) {
            Some("mix.lock") => ELIXIR,
            _ => PLAIN,
        },
    }
}

/// Whether the outline should index this file.
pub fn is_elixir_source(rel_path: &str) -> bool {
    rel_path.ends_with(".ex") || rel_path.ends_with(".exs")
}
