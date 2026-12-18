//! Deterministic synthetic quick-open candidates shaped like a Phoenix project with deps:
//! file paths (`lib/…`, `test/…`, `deps/<dep>/lib/…`), module names, `Module.function/arity`
//! labels and test labels, as `ide_index::SymbolTable::label_into` writes them. Used by the
//! benchmarks and allocation tests so they run without the corpus (nothing committed under
//! fixtures/). The share of each kind follows the corpus measured in
//! docs/perf/b-04-quickopen.md.

#![allow(dead_code)]

pub const WORDS: &[&str] = &[
    "account",
    "accounts",
    "user",
    "users",
    "token",
    "session",
    "registration",
    "confirmation",
    "reset",
    "password",
    "email",
    "settings",
    "live",
    "view",
    "component",
    "components",
    "core",
    "layout",
    "layouts",
    "page",
    "controller",
    "html",
    "json",
    "router",
    "endpoint",
    "telemetry",
    "repo",
    "schema",
    "changeset",
    "migration",
    "query",
    "builder",
    "adapter",
    "adapters",
    "postgres",
    "sql",
    "socket",
    "channel",
    "presence",
    "pubsub",
    "supervisor",
    "application",
    "worker",
    "server",
    "client",
    "config",
    "runtime",
    "release",
    "plug",
    "conn",
    "params",
    "router_helpers",
    "verified",
    "routes",
    "error",
    "errors",
    "helpers",
    "form",
    "forms",
    "input",
    "upload",
    "uploads",
    "stream",
    "streams",
    "diff",
    "engine",
    "renderer",
    "tag",
    "html_engine",
    "test",
    "case",
    "conn_case",
    "data_case",
    "fixtures",
    "factory",
    "ledger",
    "bank",
    "sample",
    "deposit",
    "withdraw",
    "transfer",
    "balance",
    "statement",
    "report",
    "async",
    "result",
    "results",
    "cache",
    "store",
    "registry",
    "dynamic",
    "naming",
    "api",
    "auth",
    "oauth",
    "notifier",
    "mailer",
    "delivery",
    "scope",
    "list",
    "map",
    "enum",
    "string",
    "integer",
    "keyword",
    "access",
    "kernel",
    "macro",
    "module",
    "code",
    "compiler",
    "parser",
    "lexer",
    "formatter",
    "inspect",
    "protocol",
    "struct",
    "behaviour",
    "callback",
    "type",
];

pub const DEPS: &[&str] = &[
    "phoenix",
    "phoenix_live_view",
    "phoenix_html",
    "phoenix_pubsub",
    "ecto",
    "ecto_sql",
    "postgrex",
    "plug",
    "plug_cowboy",
    "cowboy",
    "jason",
    "telemetry",
    "gettext",
    "swoosh",
    "finch",
    "mint",
    "castore",
    "decimal",
    "db_connection",
    "esbuild",
    "tailwind",
    "bandit",
];

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn word(&mut self) -> &'static str {
        WORDS[self.below(WORDS.len())]
    }
}

fn camel(w: &str, out: &mut String) {
    for part in w.split('_') {
        let mut c = part.chars();
        if let Some(f) = c.next() {
            out.extend(f.to_uppercase());
            out.push_str(c.as_str());
        }
    }
}

/// `n` paths: 60% project (`lib/`, `test/`), 40% `deps/`.
pub fn paths(n: usize, seed: u64) -> Vec<String> {
    let mut r = Rng::new(seed);
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        let mut s = String::new();
        let test = r.below(4) == 0;
        if r.below(10) < 4 {
            s.push_str("deps/");
            s.push_str(DEPS[r.below(DEPS.len())]);
            s.push('/');
        }
        s.push_str(if test { "test/" } else { "lib/" });
        s.push_str("my_app");
        for _ in 0..r.below(3) {
            s.push('/');
            s.push_str(r.word());
        }
        s.push('/');
        s.push_str(r.word());
        if r.below(2) == 0 {
            s.push('_');
            s.push_str(r.word());
        }
        s.push_str(if test { "_test.exs" } else { ".ex" });
        v.push(s);
    }
    v
}

/// `n` symbol labels: 15% modules, 75% functions, 10% tests.
pub fn symbols(n: usize, seed: u64) -> Vec<String> {
    let mut r = Rng::new(seed);
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        let mut s = String::new();
        camel(if r.below(3) == 0 { "phoenix" } else { "my_app" }, &mut s);
        for _ in 0..1 + r.below(3) {
            s.push('.');
            camel(r.word(), &mut s);
        }
        match r.below(20) {
            0..=2 => {}
            3..=4 => {
                s.push_str("Test \"");
                s.push_str(r.word());
                s.push(' ');
                s.push_str(r.word());
                s.push_str(" works\"");
            }
            _ => {
                s.push('.');
                s.push_str(r.word());
                if r.below(2) == 0 {
                    s.push('_');
                    s.push_str(r.word());
                }
                s.push('/');
                s.push(char::from(b'0' + r.below(4) as u8));
            }
        }
        v.push(s);
    }
    v
}

/// The 50k-candidate mixed set of the B-04 benchmarks: 20k paths and 30k symbols.
pub fn mixed_50k() -> Vec<String> {
    let mut v = paths(20_000, 1);
    v.extend(symbols(30_000, 2));
    v
}

/// What a user types, one keystroke at a time.
pub const TYPED: &[&str] = &["ac", "accoun", "mapsv", "ectoqb", "livecomp"];
