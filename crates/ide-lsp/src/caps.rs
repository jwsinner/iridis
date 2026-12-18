//! What the server offers, as data (spec §4.1): which capabilities it advertised in
//! `initialize`, so the UI can show a feature as unavailable with a reason (ticket C-04)
//! instead of failing when it is used.

use std::fmt;

use lsp_types::{
    InitializeResult, OneOf, ServerCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind,
};

use crate::pos::PositionEncoding;

/// A provider-dependent feature (spec §4.1 capability matrix rows).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Feature {
    /// Document sync (open/change/save/close). Required.
    DocumentSync,
    /// Go to definition. Required.
    Definition,
    /// Hover docs/specs. Required.
    Hover,
    /// Completion. Required.
    Completion,
    /// Diagnostics (pushed with `textDocument/publishDiagnostics`, or pulled). Required.
    Diagnostics,
    /// Document formatting. Required.
    Formatting,
    /// Find references. †
    References,
    /// Signature help. †
    SignatureHelp,
    /// Code actions. †
    CodeActions,
    /// Document symbols. †
    DocumentSymbols,
    /// HEEx completion and diagnostics. †
    Heex,
    /// Rename. Not used in alpha.
    Rename,
}

impl Feature {
    /// Every feature, in matrix order.
    pub const ALL: [Feature; 12] = [
        Feature::DocumentSync,
        Feature::Definition,
        Feature::Hover,
        Feature::Completion,
        Feature::Diagnostics,
        Feature::Formatting,
        Feature::References,
        Feature::SignatureHelp,
        Feature::CodeActions,
        Feature::DocumentSymbols,
        Feature::Heex,
        Feature::Rename,
    ];

    /// User-facing name.
    pub fn name(self) -> &'static str {
        match self {
            Self::DocumentSync => "document sync",
            Self::Definition => "go to definition",
            Self::Hover => "hover documentation",
            Self::Completion => "completion",
            Self::Diagnostics => "diagnostics",
            Self::Formatting => "formatting",
            Self::References => "find references",
            Self::SignatureHelp => "signature help",
            Self::CodeActions => "code actions",
            Self::DocumentSymbols => "document symbols",
            Self::Heex => "HEEx completion and diagnostics",
            Self::Rename => "rename",
        }
    }

    /// True for the spec's required (non-†) features.
    pub fn required(self) -> bool {
        matches!(
            self,
            Self::DocumentSync
                | Self::Definition
                | Self::Hover
                | Self::Completion
                | Self::Diagnostics
                | Self::Formatting
        )
    }
}

impl fmt::Display for Feature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Whether the server offers a feature, according to its `initialize` result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// Advertised in the server capabilities.
    Advertised,
    /// Not advertised: the feature is unavailable with this server.
    NotAdvertised,
    /// Push diagnostics: servers send them without advertising anything.
    Implicit,
    /// LSP has no capability that says (HEEx support is per language, not per method);
    /// only a test against the server can tell.
    NotDeclarable,
}

impl Support {
    /// True unless [`Support::NotAdvertised`].
    pub fn is_available(self) -> bool {
        !matches!(self, Self::NotAdvertised)
    }
}

/// How document changes are sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncKind {
    /// The server wants no change notifications.
    None,
    /// Full text on every change.
    Full,
    /// Only the changed ranges.
    Incremental,
}

/// The server's capabilities as the IDE uses them.
///
/// Invariant: `features` has one entry per [`Feature::ALL`] element, in that order.
#[derive(Clone, Debug)]
pub struct Capabilities {
    /// `serverInfo.name`, if sent.
    pub server_name: Option<String>,
    /// `serverInfo.version`, if sent.
    pub server_version: Option<String>,
    /// Negotiated position encoding.
    pub position_encoding: PositionEncoding,
    /// Change notification mode.
    pub sync: SyncKind,
    /// Whether `didSave` should carry the text.
    pub save_includes_text: bool,
    /// Characters that should trigger completion.
    pub completion_triggers: Vec<String>,
    /// Characters that should trigger signature help.
    pub signature_triggers: Vec<String>,
    features: [Support; 12],
    /// Everything the server sent, for features this type does not model yet.
    pub raw: ServerCapabilities,
}

impl Capabilities {
    /// Reads an `initialize` result. The client always offers `utf-8` and `utf-16`; a server
    /// that names no encoding gets the protocol default, UTF-16.
    pub fn from_initialize(init: InitializeResult) -> Self {
        let c = init.capabilities;
        let position_encoding = match c.position_encoding.as_ref().map(|e| e.as_str()) {
            Some("utf-8") => PositionEncoding::Utf8,
            _ => PositionEncoding::Utf16,
        };
        let (sync, save_includes_text, open_close) = match &c.text_document_sync {
            None => (SyncKind::None, false, false),
            Some(TextDocumentSyncCapability::Kind(k)) => {
                (kind(*k), false, *k != TextDocumentSyncKind::NONE)
            }
            Some(TextDocumentSyncCapability::Options(o)) => {
                let save = match &o.save {
                    Some(lsp_types::TextDocumentSyncSaveOptions::SaveOptions(s)) => {
                        s.include_text.unwrap_or(false)
                    }
                    _ => false,
                };
                (
                    o.change.map(kind).unwrap_or(SyncKind::None),
                    save,
                    o.open_close.unwrap_or(false),
                )
            }
        };
        let adv = |b: bool| {
            if b {
                Support::Advertised
            } else {
                Support::NotAdvertised
            }
        };
        let definition = one_of(&c.definition_provider);
        let hover = match &c.hover_provider {
            Some(lsp_types::HoverProviderCapability::Simple(b)) => *b,
            Some(lsp_types::HoverProviderCapability::Options(_)) => true,
            None => false,
        };
        let references = one_of(&c.references_provider);
        let formatting = one_of(&c.document_formatting_provider);
        let symbols = one_of(&c.document_symbol_provider);
        let rename = one_of(&c.rename_provider);
        let code_actions = match &c.code_action_provider {
            Some(lsp_types::CodeActionProviderCapability::Simple(b)) => *b,
            Some(lsp_types::CodeActionProviderCapability::Options(_)) => true,
            None => false,
        };
        let diagnostics = if c.diagnostic_provider.is_some() {
            Support::Advertised
        } else {
            Support::Implicit
        };
        let features = [
            adv(open_close && sync != SyncKind::None),
            adv(definition),
            adv(hover),
            adv(c.completion_provider.is_some()),
            diagnostics,
            adv(formatting),
            adv(references),
            adv(c.signature_help_provider.is_some()),
            adv(code_actions),
            adv(symbols),
            Support::NotDeclarable,
            adv(rename),
        ];
        let completion_triggers = c
            .completion_provider
            .as_ref()
            .and_then(|p| p.trigger_characters.clone())
            .unwrap_or_default();
        let signature_triggers = c
            .signature_help_provider
            .as_ref()
            .and_then(|p| p.trigger_characters.clone())
            .unwrap_or_default();
        let (server_name, server_version) = match init.server_info {
            Some(i) => (Some(i.name), i.version),
            None => (None, None),
        };
        Self {
            server_name,
            server_version,
            position_encoding,
            sync,
            save_includes_text,
            completion_triggers,
            signature_triggers,
            features,
            raw: c,
        }
    }

    /// Support for `feature`.
    pub fn support(&self, feature: Feature) -> Support {
        let i = Feature::ALL
            .iter()
            .position(|f| *f == feature)
            .expect("every feature is listed");
        self.features[i]
    }

    /// Every feature with its support, in matrix order.
    pub fn rows(&self) -> impl Iterator<Item = (Feature, Support)> + '_ {
        Feature::ALL
            .iter()
            .copied()
            .zip(self.features.iter().copied())
    }

    /// User-facing reason `feature` is unavailable, or `None` if the server offers it (or
    /// LSP cannot say; see [`Support::NotDeclarable`]).
    pub fn unavailable_reason(&self, feature: Feature) -> Option<String> {
        if self.support(feature) != Support::NotAdvertised {
            return None;
        }
        let server = match (&self.server_name, &self.server_version) {
            (Some(n), Some(v)) => format!("{n} {v}"),
            (Some(n), None) => n.clone(),
            _ => "The language server".to_owned(),
        };
        Some(format!("{server} does not offer {}.", feature.name()))
    }
}

fn one_of<T>(o: &Option<OneOf<bool, T>>) -> bool {
    match o {
        Some(OneOf::Left(b)) => *b,
        Some(OneOf::Right(_)) => true,
        None => false,
    }
}

fn kind(k: TextDocumentSyncKind) -> SyncKind {
    if k == TextDocumentSyncKind::INCREMENTAL {
        SyncKind::Incremental
    } else if k == TextDocumentSyncKind::FULL {
        SyncKind::Full
    } else {
        SyncKind::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expert 0.2.6's `initialize` result (captured from the real server, trimmed).
    pub(crate) const EXPERT_INIT: &str = r#"{"capabilities":{"callHierarchyProvider":true,
        "codeActionProvider":{"codeActionKinds":["quickfix","refactor"],"resolveProvider":false},
        "codeLensProvider":{"resolveProvider":false},
        "completionProvider":{"triggerCharacters":[".","@","&","%","^",":","!","-","~"]},
        "declarationProvider":true,"definitionProvider":true,"documentFormattingProvider":true,
        "documentSymbolProvider":true,"executeCommandProvider":{"commands":[]},
        "foldingRangeProvider":true,"hoverProvider":true,"implementationProvider":true,
        "referencesProvider":true,"selectionRangeProvider":true,
        "signatureHelpProvider":{"triggerCharacters":["(",","]},
        "textDocumentSync":{"change":2,"openClose":true,"save":true},
        "workspaceSymbolProvider":true},
        "serverInfo":{"name":"Expert","version":"0.2.6"}}"#;

    #[test]
    fn expert_capabilities() {
        let init: InitializeResult = serde_json::from_str(EXPERT_INIT).unwrap();
        let c = Capabilities::from_initialize(init);
        assert_eq!(c.position_encoding, PositionEncoding::Utf16);
        assert_eq!(c.sync, SyncKind::Incremental);
        assert!(!c.save_includes_text);
        for f in [
            Feature::DocumentSync,
            Feature::Definition,
            Feature::Hover,
            Feature::Completion,
            Feature::Formatting,
            Feature::References,
            Feature::SignatureHelp,
            Feature::CodeActions,
            Feature::DocumentSymbols,
        ] {
            assert_eq!(c.support(f), Support::Advertised, "{f}");
        }
        assert_eq!(c.support(Feature::Diagnostics), Support::Implicit);
        assert_eq!(c.support(Feature::Heex), Support::NotDeclarable);
        assert_eq!(c.support(Feature::Rename), Support::NotAdvertised);
        assert_eq!(
            c.unavailable_reason(Feature::Rename).unwrap(),
            "Expert 0.2.6 does not offer rename."
        );
        assert_eq!(c.unavailable_reason(Feature::Hover), None);
        assert!(c.completion_triggers.contains(&".".to_owned()));
        assert_eq!(c.rows().count(), Feature::ALL.len());
    }

    #[test]
    fn utf8_negotiated() {
        let init: InitializeResult = serde_json::from_str(
            r#"{"capabilities":{"positionEncoding":"utf-8","textDocumentSync":1}}"#,
        )
        .unwrap();
        let c = Capabilities::from_initialize(init);
        assert_eq!(c.position_encoding, PositionEncoding::Utf8);
        assert_eq!(c.sync, SyncKind::Full);
        assert_eq!(c.support(Feature::Definition), Support::NotAdvertised);
    }
}
