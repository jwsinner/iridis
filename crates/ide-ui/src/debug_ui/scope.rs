//! A breakpoint's "Stop In" scope (DBG-07; ADR 0608): any process, one process, the
//! process registered under a name, or a GenServer while it handles a message that matches
//! a pattern. The breakpoint editor's choices become a [`Scope`] here, and a scope becomes
//! words for the gutter tooltip. Pure functions, unit-tested without a window.

use ide_debug::features::{Feature, Features};
use ide_debug::wire::{MessageTarget, ProcId, Scope};

use super::present;

/// The editor's scope choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    /// Every process.
    Any,
    /// One process (the one selected in the Debug view when the editor opened).
    Process,
    /// The process registered under a name.
    Name,
    /// A GenServer while it handles a message matching a pattern.
    Message,
}

/// The choices with their labels, in the editor's order.
pub const SCOPE_KINDS: [(ScopeKind, &str); 4] = [
    (ScopeKind::Any, "Any Process"),
    (ScopeKind::Process, "This Process"),
    (ScopeKind::Name, "Named"),
    (ScopeKind::Message, "Handling"),
];

impl ScopeKind {
    /// The choice of a breakpoint's scope.
    pub fn of(s: &Scope) -> Self {
        match s {
            Scope::Any => Self::Any,
            Scope::Process(_) => Self::Process,
            Scope::Name(_) => Self::Name,
            Scope::Message { .. } => Self::Message,
        }
    }

    /// The engine feature the choice needs (`None`: always there).
    pub fn feature(self) -> Option<Feature> {
        match self {
            Self::Any => None,
            Self::Process | Self::Name => Some(Feature::ProcessScope),
            Self::Message => Some(Feature::MessageScope),
        }
    }

    /// Whether the attached engine can do it (ADR 0550).
    pub fn available(self, f: Features) -> bool {
        self.feature().is_none_or(|x| f.has(x))
    }
}

/// The text of the atom a user typed as a registered name, as the engine compares it
/// (`atom_to_binary/1`): `Shop.Cart` → `Elixir.Shop.Cart`, `:cart` or `cart` → `cart`.
/// `None` when it is not an atom name. No atom is created anywhere: the engine compares
/// texts.
pub fn atom_text(typed: &str) -> Option<String> {
    let s = typed.trim();
    if let Some(rest) = s.strip_prefix(':') {
        let rest = rest
            .strip_prefix('"')
            .and_then(|r| r.strip_suffix('"'))
            .unwrap_or(rest);
        return (!rest.is_empty() && rest.len() <= 255 && !rest.contains(['"', '\\']))
            .then(|| rest.to_owned());
    }
    let first = s.chars().next()?;
    if first.is_ascii_uppercase() {
        let alias = s.strip_prefix("Elixir.").unwrap_or(s);
        let ok = !alias.is_empty()
            && alias.split('.').all(|seg| {
                let mut c = seg.chars();
                c.next().is_some_and(|c| c.is_ascii_uppercase())
                    && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        return (ok && alias.len() <= 240).then(|| ["Elixir.", alias].concat());
    }
    let body = s.strip_suffix(['?', '!']).unwrap_or(s);
    let ok = (first.is_ascii_lowercase() || first == '_')
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '@');
    (ok && s.len() <= 255).then(|| s.to_owned())
}

/// The scope the editor's fields describe. `process` is the editor's process (the
/// breakpoint's own, else the one selected in the Debug view); `name` and `pattern` are
/// the typed texts. The error says what to fix.
pub fn scope_from(
    kind: ScopeKind,
    process: Option<ProcId>,
    name: &str,
    pattern: &str,
) -> Result<Scope, String> {
    let named = || {
        atom_text(name).ok_or_else(|| {
            format!(
                "\u{201c}{}\u{201d} is not a process name: write it as in Elixir (Shop.Cart or :cart)",
                name.trim()
            )
        })
    };
    match kind {
        ScopeKind::Any => Ok(Scope::Any),
        ScopeKind::Process => process
            .map(Scope::Process)
            .ok_or_else(|| "Select a paused process in the Debug view first".to_owned()),
        ScopeKind::Name if name.trim().is_empty() => {
            Err("Type the registered name (Shop.Cart or :cart)".to_owned())
        }
        ScopeKind::Name => Ok(Scope::Name(named()?.into())),
        ScopeKind::Message => {
            let target = if name.trim().is_empty() {
                MessageTarget::Process(process.ok_or_else(|| {
                    "Name the GenServer, or select its paused process in the Debug view".to_owned()
                })?)
            } else {
                MessageTarget::Name(named()?.into())
            };
            let pattern = pattern.trim();
            if pattern.is_empty() {
                return Err("Type the message pattern, e.g. {:add, _item}".to_owned());
            }
            ide_debug::pattern::parse(pattern).map_err(|e| format!("Pattern: {e}"))?;
            Ok(Scope::Message {
                target,
                pattern: pattern.into(),
            })
        }
    }
}

/// The editor's name field for a scope (an Elixir name, empty for none).
pub fn name_field(s: &Scope) -> String {
    match s {
        Scope::Name(n)
        | Scope::Message {
            target: MessageTarget::Name(n),
            ..
        } => present::atom_name(n).into_owned(),
        _ => String::new(),
    }
}

/// The editor's pattern field for a scope.
pub fn pattern_field(s: &Scope) -> &str {
    match s {
        Scope::Message { pattern, .. } => pattern,
        _ => "",
    }
}

/// The process of a scope, if it names one by pid.
pub fn process_of(s: &Scope) -> Option<ProcId> {
    match s {
        Scope::Process(p)
        | Scope::Message {
            target: MessageTarget::Process(p),
            ..
        } => Some(*p),
        _ => None,
    }
}

/// The scope in words for a tooltip, after the breakpoint's state (`""` for any process):
/// ` · only in Shop.Cart`, ` · while Shop.Cart handles {:add, _}`. `label` names a pid.
pub fn describe(s: &Scope, label: impl Fn(ProcId) -> Option<String>) -> String {
    let who = |p: ProcId| label(p).unwrap_or_else(|| present::pid_text(p.id, p.serial));
    match s {
        Scope::Any => String::new(),
        Scope::Process(p) => [" · only in ", &who(*p)].concat(),
        Scope::Name(n) => [" · only in ", &present::atom_name(n)].concat(),
        Scope::Message { target, pattern } => {
            let t = match target {
                MessageTarget::Process(p) => who(*p),
                MessageTarget::Name(n) => present::atom_name(n).into_owned(),
            };
            [" · while ", &t, " handles ", pattern].concat()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ScopeKind, atom_text, describe, name_field, pattern_field, scope_from};
    use ide_debug::wire::{MessageTarget, ProcId, Scope};

    fn pid() -> ProcId {
        ProcId {
            node: 0,
            id: 512,
            serial: 0,
            creation: 1,
        }
    }

    #[test]
    fn names_are_atom_texts() {
        assert_eq!(atom_text("Shop.Cart").as_deref(), Some("Elixir.Shop.Cart"));
        assert_eq!(
            atom_text(" Elixir.Shop.Cart ").as_deref(),
            Some("Elixir.Shop.Cart")
        );
        assert_eq!(atom_text(":cart").as_deref(), Some("cart"));
        assert_eq!(atom_text("cart_1").as_deref(), Some("cart_1"));
        assert_eq!(atom_text(":\"my cart\"").as_deref(), Some("my cart"));
        assert_eq!(atom_text("valid?").as_deref(), Some("valid?"));
        for bad in [
            "",
            "Shop.cart",
            "Shop..Cart",
            "1cart",
            "a b",
            ":",
            "Shop.Cart!",
        ] {
            assert_eq!(atom_text(bad), None, "{bad}");
        }
    }

    #[test]
    fn fields_become_scopes() {
        assert_eq!(scope_from(ScopeKind::Any, None, "x", "y"), Ok(Scope::Any));
        assert_eq!(
            scope_from(ScopeKind::Process, Some(pid()), "", ""),
            Ok(Scope::Process(pid()))
        );
        assert!(scope_from(ScopeKind::Process, None, "", "").is_err());
        assert_eq!(
            scope_from(ScopeKind::Name, None, "Shop.Cart", ""),
            Ok(Scope::Name("Elixir.Shop.Cart".into()))
        );
        assert!(scope_from(ScopeKind::Name, None, "", "").is_err());
        assert!(scope_from(ScopeKind::Name, None, "not a name", "").is_err());
        assert_eq!(
            scope_from(ScopeKind::Message, None, "Shop.Cart", " {:add, _} "),
            Ok(Scope::Message {
                target: MessageTarget::Name("Elixir.Shop.Cart".into()),
                pattern: "{:add, _}".into()
            })
        );
        assert_eq!(
            scope_from(ScopeKind::Message, Some(pid()), "", "{:add, _}"),
            Ok(Scope::Message {
                target: MessageTarget::Process(pid()),
                pattern: "{:add, _}".into()
            })
        );
        assert!(scope_from(ScopeKind::Message, None, "", "{:add, _}").is_err());
        assert!(scope_from(ScopeKind::Message, None, "Shop.Cart", "").is_err());
        let e = scope_from(ScopeKind::Message, None, "Shop.Cart", "{:add,").unwrap_err();
        assert!(e.starts_with("Pattern: "), "{e}");
    }

    #[test]
    fn scopes_read_back_and_describe() {
        let s = Scope::Message {
            target: MessageTarget::Name("Elixir.Shop.Cart".into()),
            pattern: "{:add, _}".into(),
        };
        assert_eq!(name_field(&s), "Shop.Cart");
        assert_eq!(pattern_field(&s), "{:add, _}");
        assert_eq!(ScopeKind::of(&s), ScopeKind::Message);
        assert_eq!(
            describe(&s, |_| None),
            " · while Shop.Cart handles {:add, _}"
        );
        assert_eq!(
            describe(&Scope::Process(pid()), |_| None),
            " · only in #PID<0.512.0>"
        );
        assert_eq!(
            describe(&Scope::Process(pid()), |_| Some("Shop.Cart".into())),
            " · only in Shop.Cart"
        );
        assert_eq!(
            describe(&Scope::Name("logger".into()), |_| None),
            " · only in :logger"
        );
        assert_eq!(describe(&Scope::Any, |_| None), "");
    }
}
