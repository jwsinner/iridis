//! The clause matcher (ticket O-02; ADR 0858).
//!
//! Request `0x0400` ([`CAP_CLAUSE`]) to any VM the IDE started with the helper. The
//! helper side is `helper/src/iridis_helper_clause.erl`: given a function and its
//! arguments as Elixir printed them, it says per clause which argument's pattern failed
//! and whether the guard held, so a `FunctionClauseError` the output did not explain (a
//! GenServer crash, a request) shows the failing part. It runs no code of the app and
//! creates no atoms: patterns and guards are matched by its own three-valued matcher
//! (guard BIFs only), over the loaded module's debug info; the arguments' text is read
//! with a static atoms encoder. Its heap and time are bounded.
//!
//! Like the live methods (ADR 0641) it takes the folder's [`TrustedProject`] and is refused
//! with [`RuntimeError::Untrusted`] before anything is sent when the grant is no longer
//! valid (G9). The host sends it only when the user opens a suspect, never on the edit
//! path. Events `0x0500..=0x050F` are reserved and not sent.

use std::time::Duration;

use ide_mix::TrustedProject;

use super::protocol::{CAP_CLAUSE, RuntimeError, method};
use super::session::{PendingReply, RuntimeClient};
use super::term::{DecodeError, EtfWriter, NodeId, TermTree};
use crate::channel::Message;

/// The helper's own deadline, plus the margin the host waits beyond it.
const TIMEOUT: Duration = Duration::from_millis(3000 + 1500);
/// The helper's limits (the request is refused beyond them).
pub const ARGS_MAX: usize = 32;
/// Bytes of one argument's text.
pub const ARG_MAX: usize = 16 * 1024;

/// One clause's result. `None` means the matcher could not tell (an opaque part of the
/// value, a guard it does not evaluate).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClauseResult {
    /// The clause's 1-based line in its source.
    pub line: u32,
    /// Whether each argument matched its pattern.
    pub args: Vec<Option<bool>>,
    /// Whether the guard held (`Some(true)` without a guard).
    pub guard: Option<bool>,
    /// The clause has a guard.
    pub has_guard: bool,
}

/// A CLAUSE_MATCH answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClauseMatch {
    /// The clauses, in order.
    Clauses(Vec<ClauseResult>),
    /// The module is not loaded (nothing is loaded for this).
    NotLoaded,
    /// The `.beam` on disk is not the loaded code (recompiled since).
    Stale,
    /// The module has no debug info, or another backend wrote it.
    NoDebugInfo,
    /// No function of that name and arity; the arities that exist.
    NoFunction(Vec<u32>),
    /// The VM has no Elixir to read the arguments.
    NoElixir,
}

/// The CLAUSE_MATCH payload: `module` as Elixir prints it (`Shop.Cart`, or `:lists`),
/// the function's name and the arguments' text. `None` when beyond the helper's limits.
pub fn encode_clause_match(module: &str, function: &str, args: &[String]) -> Option<Vec<u8>> {
    if args.len() > ARGS_MAX || args.iter().any(|a| a.len() > ARG_MAX) {
        return None;
    }
    let mut w = EtfWriter::new();
    w.map(3);
    w.atom("module").binary(module.as_bytes());
    w.atom("function").binary(function.as_bytes());
    w.atom("args").list(args.len() as u32);
    for a in args {
        w.binary(a.as_bytes());
    }
    w.nil();
    Some(w.finish())
}

fn tri(t: &TermTree, n: NodeId) -> Option<bool> {
    match t.as_atom(n) {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}

fn int(t: &TermTree, n: Option<NodeId>) -> Option<u32> {
    n.and_then(|n| t.as_int(n))
        .and_then(|i| u32::try_from(i).ok())
}

/// Decodes a CLAUSE_MATCH answer.
pub fn decode_clause_match(payload: &[u8]) -> Result<ClauseMatch, DecodeError> {
    let t = TermTree::decode(payload)?;
    let r = t.root();
    let status = t
        .map_get(r, "status")
        .and_then(|n| t.as_atom(n))
        .unwrap_or("");
    Ok(match status {
        "ok" => {
            let mut out = Vec::new();
            if let Some(l) = t.map_get(r, "clauses") {
                for &c in t.list(l) {
                    let args = match t.map_get(c, "args") {
                        Some(a) => t.list(a).iter().map(|n| tri(&t, *n)).collect(),
                        None => Vec::new(),
                    };
                    out.push(ClauseResult {
                        line: int(&t, t.map_get(c, "line")).unwrap_or(0),
                        args,
                        guard: t.map_get(c, "guard").and_then(|n| tri(&t, n)),
                        has_guard: t.map_get(c, "has_guard").and_then(|n| tri(&t, n)) == Some(true),
                    });
                }
            }
            ClauseMatch::Clauses(out)
        }
        "stale" => ClauseMatch::Stale,
        "no_debug_info" => ClauseMatch::NoDebugInfo,
        "no_elixir" => ClauseMatch::NoElixir,
        "no_function" => ClauseMatch::NoFunction(match t.map_get(r, "arities") {
            Some(l) => t.list(l).iter().filter_map(|n| int(&t, Some(*n))).collect(),
            None => Vec::new(),
        }),
        _ => ClauseMatch::NotLoaded,
    })
}

impl RuntimeClient {
    /// Asks which clause of `module.function` failed for `args` (as printed), and why
    /// (ADR 0858). Pure on the helper's side; refused for a revoked grant.
    pub fn clause_match(
        &self,
        grant: &TrustedProject,
        module: &str,
        function: &str,
        args: &[String],
    ) -> Result<PendingReply<ClauseMatch>, RuntimeError> {
        if !grant.is_valid() {
            return Err(RuntimeError::Untrusted);
        }
        self.require(CAP_CLAUSE, "the clause matcher")?;
        let p = encode_clause_match(module, function, args).ok_or_else(|| {
            RuntimeError::BadRequest("the arguments are beyond the clause matcher's limits".into())
        })?;
        self.send(method::CLAUSE_MATCH, &p, TIMEOUT, |m: &Message| {
            Ok(decode_clause_match(&m.payload)?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_clauses_and_statuses() {
        let mut w = EtfWriter::new();
        w.map(2);
        w.atom("status").atom("ok");
        w.atom("clauses").list(1);
        w.map(4);
        w.atom("line").int(18);
        w.atom("args").list(2).atom("true").atom("false").nil();
        w.atom("guard").atom("unknown");
        w.atom("has_guard").atom("true");
        w.nil();
        let m = decode_clause_match(&w.finish()).unwrap();
        assert_eq!(
            m,
            ClauseMatch::Clauses(vec![ClauseResult {
                line: 18,
                args: vec![Some(true), Some(false)],
                guard: None,
                has_guard: true,
            }])
        );
        let mut w = EtfWriter::new();
        w.map(2);
        w.atom("status").atom("no_function");
        w.atom("arities").list(2).int(1).int(3).nil();
        assert_eq!(
            decode_clause_match(&w.finish()).unwrap(),
            ClauseMatch::NoFunction(vec![1, 3])
        );
        assert!(encode_clause_match("Shop.Cart", "add", &["1".into()]).is_some());
        assert!(encode_clause_match("M", "f", &vec!["x".to_string(); 33]).is_none());
    }
}
