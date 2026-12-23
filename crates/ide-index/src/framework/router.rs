//! Phoenix router rules (C-23; ADR 0892): the routes a `Phoenix.Router` module defines,
//! read from its source the way Phoenix's macros would expand them.
//!
//! Handled: `scope` (path, alias and keyword forms, nesting, `alias: false`, `host:`),
//! `pipe_through` (accumulating, inherited by nested scopes), the verb macros and `match`,
//! `resources` (`only`/`except`, `singleton`, `param`, nested blocks with
//! `:<name>_<param>` member paths, Phoenix's action order), `live`, `live_session`,
//! `forward`, module-level `alias`, `if`/`unless` on `Mix.env()` (evaluated for the dev
//! environment) and `for var <- [literal strings]` comprehensions. Anything else that looks
//! like a route (a call whose first argument is a path, such as `live_dashboard "/db"`) is
//! kept as a [`RouteKind::Macro`] row: the static view knows a route is there but not what
//! it expands to, and `mix phx.routes` settles it.

use std::path::Path;

use tree_sitter::Node;

use super::syntax::{
    Aliases, alias_lit, args, atom_list, atom_lit, body, bool_lit, bracket_kw, call_name, concat,
    do_block, kw_get, last_segment, named, pos, remote_call, string_lit, text, underscore,
};
use crate::span::Pos;

/// What a route dispatches to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteKind {
    /// A controller action (`get`, `post`, …, `match`, `resources`).
    Controller,
    /// A LiveView (`live`).
    Live,
    /// A plug mounted with `forward`.
    Forward,
    /// An endpoint socket (`socket "/live", …` in the endpoint): WebSocket and long-poll.
    Socket,
    /// A call that looks like a route macro from a library (`live_dashboard "/db"`): its
    /// expansion is unknown statically.
    Macro,
}

/// One route as the static view sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// Upper-case verb as `mix phx.routes` prints it (`GET`, `*`, `WS`; `?` for macros).
    pub verb: String,
    /// Full path (`/products/:id`).
    pub path: String,
    /// What it dispatches to.
    pub kind: RouteKind,
    /// The controller, LiveView, plug or socket module (aliases expanded).
    pub module: String,
    /// The action atom's name (controllers and LiveViews), if any.
    pub action: Option<String>,
    /// Plug options as written (forwards), or the macro's name (macros).
    pub opts: Option<String>,
    /// Pipelines the route goes through, outermost first.
    pub pipelines: Vec<String>,
    /// Hosts the scope is limited to (`host: "preview."`), as written.
    pub host: Option<String>,
    /// Where the route is written (the `get`/`resources`/`live` call).
    pub at: Pos,
    /// The enclosing `if`/`unless` condition, as written.
    pub condition: Option<String>,
    /// Whether the route exists with `MIX_ENV=dev`: `Some(false)` when a `Mix.env()`
    /// condition excludes it, `None` when the condition cannot be evaluated statically.
    pub in_dev: Option<bool>,
    /// Why the static view is unsure of this row, if it is.
    pub unsure: Option<String>,
}

impl Route {
    /// The label `mix phx.routes` prints after the path (`ShopWeb.PageController :home`).
    pub fn label(&self) -> String {
        let mut s = self.module.clone();
        match (&self.kind, &self.action) {
            (RouteKind::Controller | RouteKind::Live, Some(a)) => {
                s.push_str(" :");
                s.push_str(a);
            }
            (RouteKind::Live, None) => s.push_str(" nil"),
            (RouteKind::Forward, _) => {
                s.push_str(" [");
                if let Some(o) = &self.opts {
                    s.push_str(o);
                }
                s.push(']');
            }
            _ => {}
        }
        s
    }
}

/// A router module and its routes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Router {
    /// Module name.
    pub module: String,
    /// Where `defmodule` names it.
    pub at: Pos,
    /// Routes in definition order (the order `mix phx.routes` prints them).
    pub routes: Vec<Route>,
}

/// An endpoint's sockets, as routes (`WS /live/websocket`, long-poll `GET`/`POST`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// Module name.
    pub module: String,
    /// The socket routes.
    pub sockets: Vec<Route>,
}

const VERBS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "options", "head", "connect", "trace",
];

/// Phoenix's resource actions, in the order its routes are defined.
const ACTIONS: &[&str] = &["index", "edit", "new", "show", "create", "update", "delete"];

#[derive(Clone, Debug, Default)]
struct Scope {
    /// Path segments.
    path: Vec<String>,
    /// Alias prefix; `None` when there is none (or `alias: false`).
    alias: Option<String>,
    pipes: Vec<String>,
    host: Option<String>,
    /// `for` bindings: (variable, string value).
    vars: Vec<(String, String)>,
    condition: Option<String>,
    in_dev: Option<bool>,
    /// Inherited uncertainty (an unbound variable in a scope path).
    unsure: Option<String>,
}

struct Walker<'a> {
    src: &'a [u8],
    dev_flags: &'a [String],
    aliases: Aliases,
    routes: Vec<Route>,
}

/// Reads a router module's body (`do_block` of its `defmodule`), with the module's own
/// aliases collected as they appear.
///
/// `dev_flags` are the configuration keys set to `true` for the dev environment
/// (`config :shop, dev_routes: true`), for `if Application.compile_env(:shop, :dev_routes)`.
pub(crate) fn router(
    module: &str,
    at: Pos,
    block: Node<'_>,
    src: &[u8],
    dev_flags: &[String],
) -> Router {
    let mut w = Walker {
        src,
        dev_flags,
        aliases: Aliases::default(),
        routes: Vec::new(),
    };
    let mut top = Scope {
        in_dev: Some(true),
        ..Scope::default()
    };
    w.stmts(block, &mut top);
    Router {
        module: module.to_owned(),
        at,
        routes: w.routes,
    }
}

/// True if a module body `use`s a router: `use Phoenix.Router` or `use <Web>, :router`.
pub(crate) fn is_router(block: Node<'_>, src: &[u8]) -> bool {
    uses(block, src, "Phoenix.Router", "router")
}

/// True if a module body `use`s `Phoenix.Endpoint`.
pub(crate) fn is_endpoint(block: Node<'_>, src: &[u8]) -> bool {
    uses(block, src, "Phoenix.Endpoint", "endpoint")
}

fn uses(block: Node<'_>, src: &[u8], module: &str, which: &str) -> bool {
    body(block).any(|n| {
        if call_name(n, src) != Some("use") {
            return false;
        }
        let a = args(n);
        let Some(m) = a.pos.first().and_then(|m| alias_lit(*m, src)) else {
            return false;
        };
        m == module || a.pos.get(1).and_then(|w| atom_lit(*w, src)) == Some(which)
    })
}

/// The `socket` calls of an endpoint body, as the rows `mix phx.routes` prints for them.
pub(crate) fn endpoint(module: &str, block: Node<'_>, src: &[u8]) -> Endpoint {
    let mut aliases = Aliases::default();
    let mut sockets = Vec::new();
    for n in body(block) {
        match call_name(n, src) {
            Some("alias") => aliases.add_call(n, src),
            Some("socket") => {
                let a = args(n);
                let (Some(path), Some(m)) = (
                    a.pos.first().and_then(|p| string_lit(*p, src)),
                    a.pos.get(1).and_then(|m| alias_lit(*m, src)),
                ) else {
                    continue;
                };
                let module = aliases.expand(m);
                if module == "Phoenix.LiveReloader.Socket" {
                    continue;
                }
                let kw = a.kw.or_else(|| a.pos.get(2).and_then(|l| bracket_kw(*l)));
                let off =
                    |key: &str| kw_get(kw, src, key).and_then(|v| bool_lit(v, src)) == Some(false);
                let row = |verb: &str, suffix: &str| Route {
                    verb: verb.to_owned(),
                    path: join_path(&[], &concat_path(&path, suffix)),
                    kind: RouteKind::Socket,
                    module: module.clone(),
                    action: None,
                    opts: None,
                    pipelines: Vec::new(),
                    host: None,
                    at: pos(n),
                    condition: None,
                    in_dev: Some(true),
                    unsure: None,
                };
                // Phoenix.Router.ConsoleFormatter prints these unless the option is false.
                if !off("websocket") {
                    sockets.push(row("WS", "/websocket"));
                }
                if !off("longpoll") {
                    sockets.push(row("GET", "/longpoll"));
                    sockets.push(row("POST", "/longpoll"));
                }
            }
            _ => {}
        }
    }
    Endpoint {
        module: module.to_owned(),
        sockets,
    }
}

fn concat_path(a: &str, b: &str) -> String {
    let mut s = a.trim_end_matches('/').to_owned();
    s.push_str(b);
    s
}

/// `Scope.full_path/2`: the route path joined onto the scope's segments.
fn join_path(prefix: &[String], path: &str) -> String {
    let split: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if prefix.is_empty() {
        return path.to_owned();
    }
    let mut s = String::new();
    for seg in prefix.iter().map(String::as_str).chain(split) {
        s.push('/');
        s.push_str(seg);
    }
    s
}

fn segments(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Walker<'_> {
    fn stmts(&mut self, block: Node<'_>, scope: &mut Scope) {
        for n in body(block) {
            self.stmt(n, scope);
        }
    }

    fn stmt(&mut self, n: Node<'_>, scope: &mut Scope) {
        let src = self.src;
        let Some(name) = call_name(n, src) else {
            return;
        };
        match name {
            "alias" => self.aliases.add_call(n, src),
            "pipe_through" => {
                let a = args(n);
                if let Some(p) = a.pos.first() {
                    if let Some(one) = atom_lit(*p, src) {
                        scope.pipes.push(one.to_owned());
                    } else if let Some(list) = atom_list(*p, src) {
                        scope.pipes.extend(list);
                    } else if let Some(m) = alias_lit(*p, src) {
                        scope.pipes.push(self.aliases.expand(m));
                    } else {
                        scope.pipes.push(text(*p, src).to_owned());
                    }
                }
            }
            "scope" => self.scope(n, scope),
            "live_session" => {
                if let Some(b) = do_block(n) {
                    let mut inner = scope.clone();
                    self.stmts(b, &mut inner);
                }
            }
            "resources" => self.resources(n, scope),
            "live" => self.live(n, scope),
            "forward" => self.forward(n, scope),
            "match" => {
                let a = args(n);
                let verb = a.pos.first().and_then(|v| atom_lit(*v, src)).map(|v| {
                    if v == "*" {
                        "*".to_owned()
                    } else {
                        v.to_ascii_uppercase()
                    }
                });
                if let Some(verb) = verb {
                    self.verb_route(n, &verb, 1, scope);
                }
            }
            "if" | "unless" => self.conditional(n, name == "unless", scope),
            "for" => self.comprehension(n, scope),
            v if VERBS.contains(&v) => {
                let verb = v.to_ascii_uppercase();
                self.verb_route(n, &verb, 0, scope);
            }
            "pipeline" | "plug" | "def" | "defp" | "import" | "require" | "use" | "@" => {}
            other => self.maybe_macro(n, other, scope),
        }
    }

    /// The path argument: a literal, a bound `for` variable, or an interpolated string with
    /// bound variables. Returns the path and whether it had to guess.
    fn path_arg(&self, n: Node<'_>, scope: &Scope) -> Option<(String, Option<String>)> {
        let src = self.src;
        if let Some(s) = string_lit(n, src) {
            return Some((s, None));
        }
        match n.kind() {
            "identifier" => {
                let v = text(n, src);
                match scope.vars.iter().rev().find(|(k, _)| k == v) {
                    Some((_, val)) => Some((val.clone(), None)),
                    None => Some((
                        concat_interp(v),
                        Some(concat_unsure("the path comes from the variable ", v)),
                    )),
                }
            }
            "string" => {
                let mut out = String::new();
                let mut unsure = None;
                for c in named(n) {
                    match c.kind() {
                        "quoted_content" => out.push_str(text(c, src)),
                        "interpolation" => {
                            let inner = named(c).next();
                            let bound = inner.filter(|i| i.kind() == "identifier").and_then(|i| {
                                let v = text(i, src);
                                scope.vars.iter().rev().find(|(k, _)| k == v)
                            });
                            match bound {
                                Some((_, val)) => out.push_str(val),
                                None => {
                                    let t = text(c, src);
                                    out.push_str(t);
                                    unsure = Some(concat_unsure("the path interpolates ", t));
                                }
                            }
                        }
                        _ => out.push_str(text(c, src)),
                    }
                }
                Some((out, unsure))
            }
            _ => None,
        }
    }

    /// The controller/plug argument, aliases expanded and the scope alias prepended.
    fn module_arg(&self, n: Node<'_>, scope: &Scope) -> Option<String> {
        let m = alias_lit(n, self.src)?;
        Some(self.scoped(m, scope))
    }

    fn scoped(&self, written: &str, scope: &Scope) -> String {
        let expanded = self.aliases.expand(written);
        match &scope.alias {
            Some(a) => concat(a, &expanded),
            None => expanded,
        }
    }

    fn push(&mut self, mut r: Route, scope: &Scope) {
        r.condition = scope.condition.clone();
        r.in_dev = scope.in_dev;
        if r.unsure.is_none() {
            r.unsure = scope.unsure.clone();
        }
        if r.host.is_none() {
            r.host = scope.host.clone();
        }
        self.routes.push(r);
    }

    /// `get path, Controller, :action[, opts]` (`skip` positional arguments first, for
    /// `match :verb, …`).
    fn verb_route(&mut self, n: Node<'_>, verb: &str, skip: usize, scope: &Scope) {
        let src = self.src;
        let a = args(n);
        let mut it = a.pos.iter().skip(skip);
        let (Some(p), Some(c)) = (it.next(), it.next()) else {
            return;
        };
        let Some((path, unsure)) = self.path_arg(*p, scope) else {
            return;
        };
        let action = it.next().and_then(|x| atom_lit(*x, src)).map(str::to_owned);
        let Some(module) = self.module_arg(*c, scope) else {
            return;
        };
        let mut r = route(n, verb, path, RouteKind::Controller, module, action, scope);
        r.unsure = unsure;
        self.push(r, scope);
    }

    fn scope(&mut self, n: Node<'_>, outer: &Scope) {
        let src = self.src;
        let Some(b) = do_block(n) else {
            return;
        };
        let a = args(n);
        let mut inner = outer.clone();
        let mut kw = a.kw;
        let mut it = a.pos.iter();
        // scope(path), scope(path, alias), scope(opts) and their keyword tails.
        if let Some(first) = it.next() {
            if let Some(k) = bracket_kw(*first) {
                kw = Some(k);
            } else if let Some((p, unsure)) = self.path_arg(*first, outer) {
                inner.path.extend(segments(&p));
                if unsure.is_some() {
                    inner.unsure = unsure;
                }
            } else if let Some(al) = alias_lit(*first, src) {
                self.push_alias(&mut inner, al);
            }
        }
        if let Some(second) = it.next() {
            if let Some(al) = alias_lit(*second, src) {
                self.push_alias(&mut inner, al);
            } else if let Some(k) = bracket_kw(*second) {
                kw = Some(k);
            }
        }
        if let Some(p) = kw_get(kw, src, "path").and_then(|v| self.path_arg(v, outer)) {
            inner.path.extend(segments(&p.0));
        }
        if let Some(v) = kw_get(kw, src, "alias") {
            if bool_lit(v, src) == Some(false) {
                inner.alias = None;
            } else if let Some(al) = alias_lit(v, src) {
                self.push_alias(&mut inner, al);
            }
        }
        if let Some(h) = kw_get(kw, src, "host") {
            inner.host = Some(string_lit(h, src).unwrap_or_else(|| text(h, src).to_owned()));
        }
        self.stmts(b, &mut inner);
    }

    fn push_alias(&self, scope: &mut Scope, written: &str) {
        let expanded = self.aliases.expand(written);
        scope.alias = Some(match &scope.alias {
            Some(a) => concat(a, &expanded),
            None => expanded,
        });
    }

    fn resources(&mut self, n: Node<'_>, scope: &Scope) {
        let src = self.src;
        let a = args(n);
        let (Some(p), Some(c)) = (a.pos.first(), a.pos.get(1)) else {
            return;
        };
        let Some((path, unsure)) = self.path_arg(*p, scope) else {
            return;
        };
        let Some(written) = alias_lit(*c, src) else {
            return;
        };
        let module = self.scoped(written, scope);
        let kw = a.kw.or_else(|| a.pos.get(2).and_then(|l| bracket_kw(*l)));
        let singleton = kw_get(kw, src, "singleton").and_then(|v| bool_lit(v, src)) == Some(true);
        let param = kw_get(kw, src, "param")
            .and_then(|v| string_lit(v, src))
            .unwrap_or_else(|| "id".to_owned());
        let name = kw_get(kw, src, "name")
            .and_then(|v| string_lit(v, src))
            .unwrap_or_else(|| {
                let last = last_segment(written);
                underscore(last.strip_suffix("Controller").unwrap_or(last))
            });
        let mut unsure = unsure;
        let defaults: Vec<&str> = ACTIONS
            .iter()
            .copied()
            .filter(|x| !(singleton && *x == "index"))
            .collect();
        let actions: Vec<&str> = if let Some(only) = kw_get(kw, src, "only") {
            match atom_list(only, src) {
                Some(l) => defaults
                    .iter()
                    .copied()
                    .filter(|x| l.iter().any(|y| y == x))
                    .collect(),
                None => {
                    unsure = Some("`only:` is not a literal list".to_owned());
                    defaults.clone()
                }
            }
        } else if let Some(except) = kw_get(kw, src, "except") {
            match atom_list(except, src) {
                Some(l) => defaults
                    .iter()
                    .copied()
                    .filter(|x| !l.iter().any(|y| y == x))
                    .collect(),
                None => {
                    unsure = Some("`except:` is not a literal list".to_owned());
                    defaults.clone()
                }
            }
        } else {
            defaults.clone()
        };
        let base = path.trim_end_matches('/').to_owned();
        let member = if singleton {
            base.clone()
        } else {
            let mut m = base.clone();
            m.push_str("/:");
            m.push_str(&param);
            m
        };
        for act in actions {
            let rows: &[(&str, String)] = &match act {
                "index" => [("GET", base.clone())].to_vec(),
                "show" => [("GET", member.clone())].to_vec(),
                "new" => [("GET", concat_path(&base, "/new"))].to_vec(),
                "edit" => [("GET", concat_path(&member, "/edit"))].to_vec(),
                "create" => [("POST", base.clone())].to_vec(),
                "delete" => [("DELETE", member.clone())].to_vec(),
                "update" => [("PATCH", member.clone()), ("PUT", member.clone())].to_vec(),
                _ => Vec::new(),
            };
            for (verb, p) in rows {
                let mut r = route(
                    n,
                    verb,
                    p.clone(),
                    RouteKind::Controller,
                    module.clone(),
                    Some(act.to_owned()),
                    scope,
                );
                r.unsure = unsure.clone();
                self.push(r, scope);
            }
        }
        if let Some(b) = do_block(n) {
            // Nested resources sit under `<path>/:<name>_<param>` (Phoenix's member scope).
            let mut inner = scope.clone();
            let mut nested = base;
            if !singleton {
                nested.push_str("/:");
                nested.push_str(&name);
                nested.push('_');
                nested.push_str(&param);
            }
            inner.path.extend(segments(&nested));
            if let Some(al) = kw_get(kw, src, "alias").and_then(|v| alias_lit(v, src)) {
                self.push_alias(&mut inner, al);
            }
            self.stmts(b, &mut inner);
        }
    }

    fn live(&mut self, n: Node<'_>, scope: &Scope) {
        let src = self.src;
        let a = args(n);
        let (Some(p), Some(m)) = (a.pos.first(), a.pos.get(1)) else {
            return;
        };
        let Some((path, unsure)) = self.path_arg(*p, scope) else {
            return;
        };
        let Some(module) = self.module_arg(*m, scope) else {
            return;
        };
        let action = a
            .pos
            .get(2)
            .and_then(|x| atom_lit(*x, src))
            .map(str::to_owned);
        let mut r = route(n, "GET", path, RouteKind::Live, module, action, scope);
        r.unsure = unsure;
        self.push(r, scope);
    }

    fn forward(&mut self, n: Node<'_>, scope: &Scope) {
        let src = self.src;
        let a = args(n);
        let (Some(p), Some(m)) = (a.pos.first(), a.pos.get(1)) else {
            return;
        };
        let Some((path, unsure)) = self.path_arg(*p, scope) else {
            return;
        };
        let Some(module) = self.module_arg(*m, scope) else {
            return;
        };
        let opts = match (a.pos.get(2), a.kw) {
            (Some(o), _) => {
                let t = text(*o, src);
                Some(t.trim_start_matches('[').trim_end_matches(']').to_owned())
            }
            (None, Some(k)) => Some(text(k, src).to_owned()),
            (None, None) => None,
        };
        let mut r = route(n, "*", path, RouteKind::Forward, module, None, scope);
        r.opts = opts;
        r.unsure = unsure;
        self.push(r, scope);
    }

    fn conditional(&mut self, n: Node<'_>, negate: bool, scope: &Scope) {
        let src = self.src;
        let a = args(n);
        let Some(cond) = a.pos.first().copied() else {
            return;
        };
        let value = eval_dev(cond, src, self.dev_flags).map(|v| v != negate);
        let mut written = String::new();
        if negate {
            written.push_str("unless ");
        } else {
            written.push_str("if ");
        }
        written.push_str(text(cond, src));
        let Some(b) = do_block(n) else {
            return;
        };
        let and = |outer: Option<bool>, v: Option<bool>| match (outer, v) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
        let mut inner = scope.clone();
        inner.condition = Some(written.clone());
        inner.in_dev = and(scope.in_dev, value);
        self.stmts(b, &mut inner);
        if let Some(e) = named(b).find(|c| c.kind() == "else_block") {
            let mut other = scope.clone();
            let mut w = written;
            w.insert_str(0, "not ");
            other.condition = Some(w);
            other.in_dev = and(scope.in_dev, value.map(|v| !v));
            for x in named(e) {
                self.stmt(x, &mut other);
            }
        }
    }

    fn comprehension(&mut self, n: Node<'_>, scope: &Scope) {
        let src = self.src;
        let a = args(n);
        let Some(b) = do_block(n) else {
            return;
        };
        let Some(gen_) = a.pos.first().filter(|g| g.kind() == "binary_operator") else {
            return;
        };
        let (Some(l), Some(r)) = (
            gen_.child_by_field_name("left"),
            gen_.child_by_field_name("right"),
        ) else {
            return;
        };
        let var = text(l, src).to_owned();
        let values: Option<Vec<String>> = if r.kind() == "list" {
            named(r).map(|v| string_lit(v, src)).collect()
        } else {
            None
        };
        match values {
            Some(vals) => {
                for v in vals {
                    let mut inner = scope.clone();
                    inner.vars.push((var.clone(), v));
                    self.stmts(b, &mut inner);
                }
            }
            None => {
                let mut inner = scope.clone();
                inner.unsure = Some(concat_unsure(
                    "inside a `for` over a value that is not a literal list: ",
                    text(r, src),
                ));
                self.stmts(b, &mut inner);
            }
        }
    }

    /// A call whose first argument is a path: a library's route macro.
    fn maybe_macro(&mut self, n: Node<'_>, name: &str, scope: &Scope) {
        let a = args(n);
        let Some((path, _)) = a
            .pos
            .first()
            .and_then(|p| string_lit(*p, self.src))
            .filter(|p| p.starts_with('/'))
            .map(|p| (p, ()))
        else {
            return;
        };
        let mut r = route(n, "?", path, RouteKind::Macro, String::new(), None, scope);
        r.opts = Some(name.to_owned());
        r.unsure = Some(concat_unsure(
            "defined by a macro; mix phx.routes shows what it expands to: ",
            name,
        ));
        self.push(r, scope);
    }
}

fn concat_interp(v: &str) -> String {
    let mut s = String::from("#{");
    s.push_str(v);
    s.push('}');
    s
}

fn concat_unsure(a: &str, b: &str) -> String {
    let mut s = String::with_capacity(a.len() + b.len());
    s.push_str(a);
    s.push_str(b);
    s
}

/// Evaluates a condition for `MIX_ENV=dev`: `Mix.env() == :dev`, `!=`, `in [...]`,
/// `not in`, `and`/`or`/`not` of those. `None` when it depends on anything else.
fn eval_dev(n: Node<'_>, src: &[u8], flags: &[String]) -> Option<bool> {
    let is_env = |x: Node<'_>| {
        remote_call(x, src) == Some(("Mix", "env")) || (call_name(x, src) == Some("config_env"))
    };
    match n.kind() {
        "binary_operator" => {
            let l = n.child_by_field_name("left")?;
            let r = n.child_by_field_name("right")?;
            let op = n.child_by_field_name("operator").map(|o| text(o, src))?;
            match op {
                "==" | "!=" | "===" | "!==" if is_env(l) => {
                    let v = atom_lit(r, src)? == "dev";
                    Some(if op.starts_with('!') { !v } else { v })
                }
                "in" | "not in" if is_env(l) => {
                    let list = atom_list(r, src)?;
                    let v = list.iter().any(|x| x == "dev");
                    Some(if op == "in" { v } else { !v })
                }
                "and" | "&&" => Some(eval_dev(l, src, flags)? && eval_dev(r, src, flags)?),
                "or" | "||" => Some(eval_dev(l, src, flags)? || eval_dev(r, src, flags)?),
                _ => None,
            }
        }
        "unary_operator" => {
            let op = n.child_by_field_name("operator").map(|o| text(o, src))?;
            let x = n.child_by_field_name("operand")?;
            matches!(op, "not" | "!").then_some(())?;
            Some(!eval_dev(x, src, flags)?)
        }
        "block" => named(n).next().and_then(|x| eval_dev(x, src, flags)),
        // `Application.compile_env(:app, :key)`: true when the dev config sets the key.
        "call" if remote_call(n, src) == Some(("Application", "compile_env")) => {
            let a = args(n);
            let key = a.pos.get(1).and_then(|k| atom_lit(*k, src))?;
            flags.iter().any(|f| f == key).then_some(true)
        }
        _ => None,
    }
}

/// True if `path` (a project-relative file) is where a Phoenix project usually keeps its
/// router, for ordering several routers (the conventional one first).
pub(crate) fn conventional_router(path: &Path) -> bool {
    path.file_name().is_some_and(|f| f == "router.ex")
}

/// A route row at `n` under `scope` (the walker fills in options and conditions).
fn route(
    n: Node<'_>,
    verb: &str,
    path: String,
    kind: RouteKind,
    module: String,
    action: Option<String>,
    scope: &Scope,
) -> Route {
    Route {
        verb: verb.to_owned(),
        path: join_path(&scope.path, &path),
        kind,
        module,
        action,
        opts: None,
        pipelines: scope.pipes.clone(),
        host: None,
        at: pos(n),
        condition: None,
        in_dev: Some(true),
        unsure: None,
    }
}
