//! Elixir editing rules for gpui-kit's editor (spec C0): brackets and auto-closing pairs,
//! indentation on Enter, the auto-pairing context, and the language provider that installs
//! them (ADR 0151).
//!
//! gpui-kit reads editing rules from one global [`LanguageProvider`]. gpui-component installs
//! its own (no Elixir rules, and a syntax-context provider that reparses the whole file);
//! [`init`] replaces it with [`Languages`], which keeps gpui-component's rules for plain text
//! and JSON and adds Elixir's, answering the string/comment context from the tab's parse
//! ([`super::syntax::ElixirContext`]).

use std::rc::Rc;
use std::sync::LazyLock;

use gpui_kit::App;
use gpui_kit::SharedString;
use gpui_kit::component::input::language_config::LanguageConfig;
use gpui_kit::component::input::{
    AutoClosingPair, BracketPair, IndentationRules, LanguageProvider, SyntaxContext,
    SyntaxContextProvider, set_language_provider,
};
use regex::Regex;

/// Text before the caret that opens an indented block on Enter: a trailing `do`, `->`,
/// `fn`, `else`/`after`/`rescue`/`catch`, or an opening bracket (keyword `do:` excluded).
const INCREASE: &str =
    r"(?:^|[^\w:])(?:do|fn|else|after|rescue|catch)\s*$|->\s*$|[\(\[\{]\s*$|<<\s*$";
/// Text after the caret that closes the block on the new line (`end`, a closing bracket,
/// or a continuation keyword): Enter before it dedents.
const DECREASE: &str = r"^\s*(?:end\b|else\b|after\b|rescue\b|catch\b|[\)\]\}]|>>)";

static ELIXIR: LazyLock<LanguageConfig> = LazyLock::new(elixir_config);

fn elixir_config() -> LanguageConfig {
    let not_in = [SyntaxContext::String, SyntaxContext::Comment];
    LanguageConfig::default()
        .brackets([
            BracketPair::new("(", ")"),
            BracketPair::new("[", "]"),
            BracketPair::new("{", "}"),
            BracketPair::new("<<", ">>"),
        ])
        .auto_closing_pairs(
            [
                AutoClosingPair::new("(", ")"),
                AutoClosingPair::new("[", "]"),
                AutoClosingPair::new("{", "}"),
                AutoClosingPair::new("\"", "\""),
                AutoClosingPair::new("'", "'"),
            ]
            .into_iter()
            .map(|p| p.not_in(not_in)),
        )
        .indentation_rules(IndentationRules::new(
            Regex::new(INCREASE).expect("valid regex"),
            Regex::new(DECREASE).expect("valid regex"),
        ))
}

/// The app's language provider (see the module docs).
struct Languages {
    elixir: Rc<LanguageConfig>,
    text: Rc<LanguageConfig>,
    json: Rc<LanguageConfig>,
    other: Rc<LanguageConfig>,
}

impl LanguageProvider for Languages {
    fn language_name(&self, name: &str) -> SharedString {
        match name {
            "ex" | "exs" => SharedString::new_static("elixir"),
            _ => name.to_lowercase().into(),
        }
    }

    fn config(&self, name: &str) -> Rc<LanguageConfig> {
        match name {
            "elixir" => self.elixir.clone(),
            "text" => self.text.clone(),
            "json" => self.json.clone(),
            _ => self.other.clone(),
        }
    }

    fn syntax_context_provider(&self, name: &str) -> Option<Rc<dyn SyntaxContextProvider>> {
        (name == "elixir").then(|| Rc::new(super::syntax::ElixirContext) as Rc<_>)
    }
}

/// Installs the language provider. Call after `gpui_kit::init` (which installs
/// gpui-component's).
pub fn init(cx: &mut App) {
    let json_not_in = [SyntaxContext::String, SyntaxContext::Comment];
    set_language_provider(
        Rc::new(Languages {
            elixir: Rc::new(ELIXIR.clone()),
            text: Rc::new(
                LanguageConfig::default()
                    .brackets([])
                    .auto_closing_pairs([]),
            ),
            json: Rc::new(
                LanguageConfig::default()
                    .brackets([BracketPair::new("{", "}"), BracketPair::new("[", "]")])
                    .auto_closing_pairs(
                        [
                            AutoClosingPair::new("{", "}"),
                            AutoClosingPair::new("[", "]"),
                            AutoClosingPair::new("\"", "\""),
                        ]
                        .into_iter()
                        .map(|p| p.not_in(json_not_in)),
                    ),
            ),
            other: Rc::new(LanguageConfig::default()),
        }),
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_rules() {
        let inc = Regex::new(INCREASE).unwrap();
        for yes in [
            "defmodule A do",
            "  def f(x) do  ",
            "  case x do",
            "    {:ok, v} ->",
            "  Enum.map(list, fn",
            "  else",
            "  deps = [",
            "  %{",
        ] {
            assert!(inc.is_match(yes), "{yes:?}");
        }
        for no in ["  def f(x), do: x", "  x = done", "  :ok", "  undo"] {
            assert!(!inc.is_match(no), "{no:?}");
        }
        let dec = Regex::new(DECREASE).unwrap();
        for yes in ["end", "  end)", "]", "  else", "}"] {
            assert!(dec.is_match(yes), "{yes:?}");
        }
        assert!(!dec.is_match("ending = 1"));
    }
}
