//! What the generator form chose ([`GenSpec`]) and the exact command it runs
//! ([`GenSpec::command`]; ADR 0511). The command shown is `MixCommand::display` of the same
//! arguments the preview passes to the supervisor.
//!
//! - Module names follow Phoenix's own check (`Mix.Phoenix.Schema.valid?/1`): `Catalog`,
//!   `Catalog.Item`.
//! - Options are passed only when the form changes them from the generator's default, and
//!   only when the installed Phoenix lists them ([`Supported`], read from its task sources
//!   without running anything).
//! - Questions a generator would ask are answered by flags where one exists
//!   (`--merge-with-existing-context`, `--live`/`--no-live`); Igniter tasks get `--yes`,
//!   because the preview is the confirmation (they run in the scratch copy).

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

use super::fields::{self, Field, FieldError};
use crate::new_project::MixCommand;

/// A generator.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Generator {
    /// `mix phx.gen.live`: LiveViews, context, schema, migration, tests.
    Live,
    /// `mix phx.gen.html`: controller, templates, context, schema, migration, tests.
    Html,
    /// `mix phx.gen.json`: JSON controller, context, schema, migration, tests.
    Json,
    /// `mix phx.gen.context`: context, schema, migration, tests.
    Context,
    /// `mix phx.gen.schema`: schema and migration.
    Schema,
    /// `mix phx.gen.auth`: accounts, sessions, LiveViews or controllers, router edits.
    Auth,
    /// `mix ecto.gen.migration`.
    Migration,
    /// Any other task (`igniter.*`, a package's `*.install`, other `phx.gen.*`), with
    /// arguments typed by the user.
    Task(String),
}

impl Generator {
    /// The Mix task.
    pub fn task(&self) -> &str {
        match self {
            Generator::Live => "phx.gen.live",
            Generator::Html => "phx.gen.html",
            Generator::Json => "phx.gen.json",
            Generator::Context => "phx.gen.context",
            Generator::Schema => "phx.gen.schema",
            Generator::Auth => "phx.gen.auth",
            Generator::Migration => "ecto.gen.migration",
            Generator::Task(t) => t,
        }
    }

    /// A short title for the form ("LiveView", "Authentication").
    pub fn label(&self) -> &str {
        match self {
            Generator::Live => "LiveView",
            Generator::Html => "HTML",
            Generator::Json => "JSON",
            Generator::Context => "Context",
            Generator::Schema => "Schema",
            Generator::Auth => "Authentication",
            Generator::Migration => "Migration",
            Generator::Task(t) => t,
        }
    }

    /// One line on what it writes.
    pub fn about(&self) -> &'static str {
        match self {
            Generator::Live => "LiveViews, a context, a schema, a migration and tests",
            Generator::Html => "A controller, templates, a context, a schema and tests",
            Generator::Json => "A JSON controller, a context, a schema and tests",
            Generator::Context => "A context with a schema, a migration and tests",
            Generator::Schema => "An Ecto schema and its migration",
            Generator::Auth => "Registration, log-in and settings, with router edits",
            Generator::Migration => "An empty, timestamped Ecto migration",
            Generator::Task(_) => "Runs the task in the scratch copy and shows what it changed",
        }
    }

    /// The built-in generators, in the order the form lists them.
    pub const BUILT_IN: [Generator; 7] = [
        Generator::Live,
        Generator::Html,
        Generator::Json,
        Generator::Context,
        Generator::Schema,
        Generator::Auth,
        Generator::Migration,
    ];

    /// Has a context argument.
    pub fn has_context(&self) -> bool {
        matches!(
            self,
            Generator::Live
                | Generator::Html
                | Generator::Json
                | Generator::Context
                | Generator::Auth
        )
    }

    /// Has the schema and table arguments.
    pub fn has_schema(&self) -> bool {
        self.has_context() || matches!(self, Generator::Schema)
    }

    /// Takes a field list.
    pub fn has_fields(&self) -> bool {
        self.has_schema() && !matches!(self, Generator::Auth)
    }

    /// A Phoenix generator built on `phx.gen.context`'s options.
    fn context_based(&self) -> bool {
        matches!(
            self,
            Generator::Live | Generator::Html | Generator::Json | Generator::Context
        )
    }

    /// The task source whose `@switches` say which options exist (relative to
    /// `deps/phoenix/lib/mix/tasks`).
    fn switches_file(&self) -> Option<&'static str> {
        if self.context_based() {
            Some("phx.gen.context.ex")
        } else {
            match self {
                Generator::Schema => Some("phx.gen.schema.ex"),
                Generator::Auth => Some("phx.gen.auth.ex"),
                _ => None,
            }
        }
    }

    /// An Igniter task (`igniter.*`, or an installer the catalog found built on Igniter):
    /// it accepts `--yes`.
    pub fn is_igniter(&self, installers: &[String]) -> bool {
        match self {
            Generator::Task(t) => t.starts_with("igniter.") || installers.iter().any(|i| i == t),
            _ => false,
        }
    }
}

/// Scope option (Phoenix 1.8).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// The app's default scope, if it has one (no flag).
    #[default]
    Default,
    /// `--no-scope`.
    None,
    /// `--scope <name>`.
    Named(String),
}

/// `phx.gen.auth --hashing-lib`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HashingLib {
    /// bcrypt (the default; no flag).
    #[default]
    Bcrypt,
    /// `--hashing-lib pbkdf2`.
    Pbkdf2,
    /// `--hashing-lib argon2`.
    Argon2,
}

impl HashingLib {
    /// Every value, in the form's order.
    pub const ALL: [HashingLib; 3] = [HashingLib::Bcrypt, HashingLib::Pbkdf2, HashingLib::Argon2];

    /// The flag's value.
    pub fn name(self) -> &'static str {
        match self {
            HashingLib::Bcrypt => "bcrypt",
            HashingLib::Pbkdf2 => "pbkdf2",
            HashingLib::Argon2 => "argon2",
        }
    }
}

/// Options; the defaults are the generators' own, so an untouched form adds no option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenOptions {
    /// `--binary-id`.
    pub binary_id: bool,
    /// Generate the context (`--no-context` when false; live/html/json).
    pub context: bool,
    /// Generate the schema (`--no-schema` when false; live/html/json/context).
    pub schema: bool,
    /// Generate the migration (`--no-migration` when false).
    pub migration: bool,
    /// `--merge-with-existing-context`: add to an existing context without asking.
    pub merge_context: bool,
    /// Scope (Phoenix 1.8).
    pub scope: Scope,
    /// `--web <Namespace>` (empty: none).
    pub web: String,
    /// `--context-app <app>` (umbrella; empty: none).
    pub context_app: String,
    /// `--repo <Module>` (migration, schema; empty: the app's repo).
    pub repo: String,
    /// Auth: LiveView (`--live`) or controllers (`--no-live`). Always passed, so
    /// `phx.gen.auth` does not ask.
    pub auth_live: bool,
    /// Auth: the password hashing library.
    pub hashing: HashingLib,
}

impl Default for GenOptions {
    fn default() -> Self {
        GenOptions {
            binary_id: false,
            context: true,
            schema: true,
            migration: true,
            merge_context: true,
            scope: Scope::Default,
            web: String::new(),
            context_app: String::new(),
            repo: String::new(),
            auth_live: true,
            hashing: HashingLib::Bcrypt,
        }
    }
}

/// The options a generator lists in its `@switches` (keys as Elixir writes them:
/// `binary_id`, `merge_with_existing_context`, `no_scope`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Supported {
    /// Per task name, its switches. A task not listed is assumed to take every option
    /// the form offers for it (an unknown Phoenix: the generator reports what it lacks).
    pub switches: std::collections::BTreeMap<String, BTreeSet<String>>,
}

impl Supported {
    /// Reads the switches of Phoenix's generators from `deps/phoenix` under `root` (the
    /// Mix project; dependencies are shared by umbrella apps). Reads a few small files.
    pub fn scan(root: &Path) -> Supported {
        let dir = root.join("deps/phoenix/lib/mix/tasks");
        let mut s = Supported::default();
        for g in Generator::BUILT_IN {
            let Some(file) = g.switches_file() else {
                continue;
            };
            if let Ok(text) = std::fs::read_to_string(dir.join(file)) {
                s.switches.insert(g.task().to_owned(), switch_keys(&text));
            }
        }
        s
    }

    /// Whether `g` takes `--<key>` (with `_` for `-`).
    pub fn has(&self, g: &Generator, key: &str) -> bool {
        let task = match g {
            g if g.context_based() => "phx.gen.context",
            g => g.task(),
        };
        // Live/html/json parse their own switches too, but share context's for these.
        self.switches
            .get(task)
            .or_else(|| self.switches.get(g.task()))
            .is_none_or(|k| k.contains(key))
    }
}

/// The keys of the first `@switches [...]` list in an Elixir source.
pub fn switch_keys(src: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(at) = src.find("@switches") else {
        return out;
    };
    let rest = &src[at..];
    let Some(open) = rest.find('[') else {
        return out;
    };
    let Some(close) = rest[open..].find(']') else {
        return out;
    };
    for part in rest[open + 1..open + close].split(',') {
        if let Some((k, _)) = part.split_once(':') {
            let k = k.trim();
            if fields::is_snake(k) {
                out.insert(k.to_owned());
            }
        }
    }
    out
}

/// Everything the form holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenSpec {
    /// Which generator.
    pub generator: Generator,
    /// Context module (`Catalog`; auth: `Accounts`).
    pub context: String,
    /// Schema module (`Product`; auth: `User`).
    pub schema: String,
    /// Table (`products`; auth: `users`).
    pub table: String,
    /// Fields (blank rows are skipped).
    pub fields: Vec<Field>,
    /// Options.
    pub options: GenOptions,
    /// `ecto.gen.migration`'s name (`add_sku_to_products`).
    pub migration: String,
    /// A task's arguments as typed (split like a shell would).
    pub task_args: String,
}

impl GenSpec {
    /// A form with the generator's usual example names.
    pub fn new(generator: Generator) -> Self {
        let (context, schema, table) = match generator {
            Generator::Auth => ("Accounts", "User", "users"),
            _ => ("", "", ""),
        };
        GenSpec {
            generator,
            context: context.to_owned(),
            schema: schema.to_owned(),
            table: table.to_owned(),
            fields: Vec::new(),
            options: GenOptions::default(),
            migration: String::new(),
            task_args: String::new(),
        }
    }
}

/// Which input an error belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpecField {
    /// The context.
    Context,
    /// The schema.
    Schema,
    /// The table.
    Table,
    /// A field (its index).
    Field(usize),
    /// The field list as a whole (shown in the footer, not under a row).
    Fields,
    /// The migration name.
    Migration,
    /// The task or its arguments.
    Task,
    /// An option.
    Option,
}

/// Why the form cannot run yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecError {
    /// The input.
    pub field: SpecField,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// `^[A-Z]\w*(\.[A-Z]\w*)*$` (Phoenix's `Schema.valid?/1`).
pub fn is_module(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|seg| {
            let mut b = seg.bytes();
            matches!(b.next(), Some(c) if c.is_ascii_uppercase())
                && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

/// `Macro.underscore/1` for module names: `CatalogItem` → `catalog_item`,
/// `Catalog.Item` → `catalog/item`, `HTTPClient` → `http_client`.
pub fn underscore(module: &str) -> String {
    let mut out = String::with_capacity(module.len() + 4);
    for (si, seg) in module.split('.').enumerate() {
        if si > 0 {
            out.push('/');
        }
        let cs: Vec<char> = seg.chars().collect();
        for (i, &c) in cs.iter().enumerate() {
            if c.is_ascii_uppercase() {
                let prev = i.checked_sub(1).map(|p| cs[p]);
                let next = cs.get(i + 1).copied();
                let boundary = match prev {
                    Some(p) if p.is_ascii_lowercase() || p.is_ascii_digit() => true,
                    Some(p) if p.is_ascii_uppercase() => {
                        next.is_some_and(|n| n.is_ascii_lowercase())
                    }
                    _ => false,
                };
                if boundary {
                    out.push('_');
                }
                out.push(c.to_ascii_lowercase());
            } else {
                out.push(c);
            }
        }
    }
    out
}

/// A table name for a schema module (its last segment, underscored, made plural the
/// simple English way). The form fills the table with it until the user edits it.
pub fn default_table(schema: &str) -> String {
    let last = schema.rsplit('.').next().unwrap_or(schema);
    if !is_module(last) {
        return String::new();
    }
    plural(&underscore(last))
}

/// `item` → `items`, `category` → `categories`, `box` → `boxes`, `bus` → `buses`.
pub fn plural(s: &str) -> String {
    let b = s.as_bytes();
    let n = b.len();
    if n >= 2 && b[n - 1] == b'y' && !b"aeiou".contains(&b[n - 2]) {
        return format!("{}ies", &s[..n - 1]);
    }
    if s.ends_with('s')
        || s.ends_with('x')
        || s.ends_with('z')
        || s.ends_with("ch")
        || s.ends_with("sh")
    {
        return format!("{s}es");
    }
    format!("{s}s")
}

/// Splits arguments the way a POSIX shell would for plain words, quotes and backslashes
/// (no variables, no globs): what the task field accepts.
pub fn split_args(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut any = false;
    let mut quote: Option<char> = None;
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('\''), c) => cur.push(c),
            (_, '\\') => {
                if let Some(n) = it.next() {
                    cur.push(n);
                }
                any = true;
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if quote.is_some() {
        return Err("a quote is not closed".to_owned());
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

/// What the command needs from the project to be checked fully.
#[derive(Clone, Debug, Default)]
pub struct Checks<'a> {
    /// The app's base module (`Shop`): a context may not have its name.
    pub app_module: Option<&'a str>,
    /// What the installed Phoenix supports.
    pub supported: Option<&'a Supported>,
    /// Igniter installers found in `deps/` (they get `--yes`).
    pub installers: &'a [String],
}

impl GenSpec {
    /// Every problem with the form, in input order (empty: ready to run).
    pub fn errors(&self, checks: &Checks<'_>) -> Vec<SpecError> {
        let mut errs = Vec::new();
        let g = &self.generator;
        let err = |field, message: String| SpecError { field, message };
        if g.has_context() {
            let c = self.context.trim();
            if c.is_empty() {
                errs.push(err(
                    SpecField::Context,
                    "Name the context, e.g. Catalog".into(),
                ));
            } else if !is_module(c) {
                errs.push(err(
                    SpecField::Context,
                    format!("`{c}` is not a module name: start each part with a capital"),
                ));
            } else if checks.app_module == Some(c) {
                errs.push(err(
                    SpecField::Context,
                    format!("`{c}` is the application's own module; pick another name"),
                ));
            }
        }
        if g.has_schema() {
            let s = self.schema.trim();
            if s.is_empty() {
                errs.push(err(
                    SpecField::Schema,
                    "Name the schema, e.g. Product".into(),
                ));
            } else if !is_module(s) {
                errs.push(err(
                    SpecField::Schema,
                    format!("`{s}` is not a module name: start each part with a capital"),
                ));
            } else if g.has_context() && s == self.context.trim() {
                errs.push(err(
                    SpecField::Schema,
                    "The schema needs a different name from the context".into(),
                ));
            }
            let t = self.table.trim();
            if t.is_empty() {
                errs.push(err(
                    SpecField::Table,
                    "Name the table, e.g. products".into(),
                ));
            } else if !fields::is_snake(t) {
                errs.push(err(
                    SpecField::Table,
                    format!("`{t}` is not a table name: lower case letters, digits and _"),
                ));
            }
        }
        if g.has_fields() {
            for FieldError { index, message } in fields::validate(&self.fields) {
                errs.push(err(SpecField::Field(index), message));
            }
            // phx.gen.live, phx.gen.html and phx.gen.json stop with "No attributes
            // provided" when given none, so say so before Preview copies the project.
            if matches!(g, Generator::Live | Generator::Html | Generator::Json)
                && self.fields.iter().all(fields::is_blank)
            {
                errs.push(err(
                    SpecField::Fields,
                    "Add at least one field, e.g. name:string".into(),
                ));
            }
        }
        if matches!(g, Generator::Migration) {
            let m = self.migration.trim();
            if m.is_empty() {
                errs.push(err(
                    SpecField::Migration,
                    "Name the migration, e.g. add_sku_to_products".into(),
                ));
            } else if !fields::is_snake(m) {
                errs.push(err(
                    SpecField::Migration,
                    format!("`{m}`: use lower case letters, digits and _"),
                ));
            }
        }
        if let Generator::Task(t) = g {
            if t.trim().is_empty() || t.contains(char::is_whitespace) {
                errs.push(err(SpecField::Task, "Name one Mix task".into()));
            }
            if let Err(e) = split_args(&self.task_args) {
                errs.push(err(SpecField::Task, e));
            }
        }
        let o = &self.options;
        for (on, flag, label) in [
            (!o.web.trim().is_empty(), "web", "--web"),
            (
                !o.context_app.trim().is_empty(),
                "context_app",
                "--context-app",
            ),
        ] {
            if on
                && let Some(sup) = checks.supported
                && !sup.has(g, flag)
            {
                errs.push(err(
                    SpecField::Option,
                    format!("{label} is not supported by this Phoenix"),
                ));
            }
        }
        if !o.web.trim().is_empty() && !is_module(o.web.trim()) {
            errs.push(err(
                SpecField::Option,
                format!("--web: `{}` is not a module name", o.web.trim()),
            ));
        }
        if !o.repo.trim().is_empty() && !is_module(o.repo.trim()) {
            errs.push(err(
                SpecField::Option,
                format!("--repo: `{}` is not a module name", o.repo.trim()),
            ));
        }
        if let Scope::Named(n) = &o.scope
            && !fields::is_snake(n.trim())
        {
            errs.push(err(
                SpecField::Option,
                format!("--scope: `{}` is not a scope name", n.trim()),
            ));
        }
        errs
    }

    /// The command (`mix` arguments), or the problems. Options the installed Phoenix does
    /// not list are left out (the form greys them).
    pub fn command(&self, checks: &Checks<'_>) -> Result<MixCommand, Vec<SpecError>> {
        let errs = self.errors(checks);
        if !errs.is_empty() {
            return Err(errs);
        }
        let g = &self.generator;
        let o = &self.options;
        let has = |key: &str| checks.supported.is_none_or(|s| s.has(g, key));
        let mut a: Vec<String> = vec![g.task().to_owned()];
        if g.has_context() {
            a.push(self.context.trim().to_owned());
        }
        if g.has_schema() {
            a.push(self.schema.trim().to_owned());
            a.push(self.table.trim().to_owned());
        }
        if g.has_fields() {
            a.extend(
                self.fields
                    .iter()
                    .filter(|f| !fields::is_blank(f))
                    .map(Field::arg),
            );
        }
        match g {
            Generator::Migration => a.push(self.migration.trim().to_owned()),
            Generator::Task(_) => {
                let args = split_args(&self.task_args).unwrap_or_default();
                let yes = g.is_igniter(checks.installers)
                    && !args.iter().any(|x| x == "--yes" || x == "-y");
                a.extend(args);
                if yes {
                    a.push("--yes".to_owned());
                }
            }
            _ => {}
        }
        let mut flag = |on: bool, key: &str, f: &str| {
            if on && has(key) {
                a.push(f.to_owned());
            }
        };
        if g.has_schema() || matches!(g, Generator::Auth) {
            flag(o.binary_id, "binary_id", "--binary-id");
        }
        if matches!(g, Generator::Live | Generator::Html | Generator::Json) {
            flag(!o.context, "context", "--no-context");
        }
        if g.context_based() {
            flag(!o.schema, "schema", "--no-schema");
        }
        if g.context_based() || matches!(g, Generator::Schema) {
            flag(!o.migration, "migration", "--no-migration");
        }
        if g.context_based() || matches!(g, Generator::Auth) {
            flag(
                o.merge_context,
                "merge_with_existing_context",
                "--merge-with-existing-context",
            );
        }
        if matches!(g, Generator::Auth) {
            flag(o.auth_live, "live", "--live");
            flag(!o.auth_live, "live", "--no-live");
            if o.hashing != HashingLib::Bcrypt && has("hashing_lib") {
                a.push("--hashing-lib".to_owned());
                a.push(o.hashing.name().to_owned());
            }
        }
        if g.context_based() || matches!(g, Generator::Schema) {
            match &o.scope {
                Scope::Default => {}
                Scope::None => {
                    if has("no_scope") {
                        a.push("--no-scope".to_owned());
                    }
                }
                Scope::Named(n) => {
                    if has("scope") {
                        a.push("--scope".to_owned());
                        a.push(n.trim().to_owned());
                    }
                }
            }
        }
        let mut value = |v: &str, key: &str, f: &str| {
            let v = v.trim();
            if !v.is_empty() && has(key) {
                a.push(f.to_owned());
                a.push(v.to_owned());
            }
        };
        if g.has_schema() {
            value(&o.web, "web", "--web");
            value(&o.context_app, "context_app", "--context-app");
        }
        if matches!(g, Generator::Schema | Generator::Migration) {
            value(&o.repo, "repo", "--repo");
        }
        Ok(MixCommand { args: a })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> GenSpec {
        let mut s = GenSpec::new(Generator::Live);
        s.context = "Catalog".into();
        s.schema = "Item".into();
        s.table = "items".into();
        s.fields = vec![Field::new("name", "string"), Field::new("price", "decimal")];
        s
    }

    #[test]
    fn live_command_and_options() {
        let c = Checks::default();
        let mut s = live();
        assert_eq!(
            s.command(&c).unwrap().display(),
            "mix phx.gen.live Catalog Item items name:string price:decimal \
             --merge-with-existing-context"
        );
        s.options.binary_id = true;
        s.options.context = false;
        s.options.merge_context = false;
        s.options.scope = Scope::None;
        s.options.web = "Admin".into();
        assert_eq!(
            s.command(&c).unwrap().args[6..],
            [
                "--binary-id",
                "--no-context",
                "--no-scope",
                "--web",
                "Admin"
            ]
        );
    }

    #[test]
    fn a_resource_needs_a_field() {
        let c = Checks::default();
        for g in [Generator::Live, Generator::Html, Generator::Json] {
            let mut s = live();
            s.generator = g.clone();
            s.fields = vec![Field::new("", "string")];
            assert!(fields::is_blank(&s.fields[0]), "{g:?}");
            let e = s.command(&c).unwrap_err();
            assert_eq!(e.len(), 1, "{g:?}: {e:?}");
            assert_eq!(e[0].field, SpecField::Fields);
            s.fields.clear();
            assert!(s.command(&c).is_err(), "{g:?} with no rows");
        }
        // A schema or a context alone may have no fields (Phoenix accepts that).
        for g in [Generator::Schema, Generator::Context] {
            let mut s = live();
            s.generator = g.clone();
            s.fields.clear();
            assert!(s.command(&c).is_ok(), "{g:?}");
        }
    }

    #[test]
    fn auth_always_says_live_or_not() {
        let c = Checks::default();
        let mut s = GenSpec::new(Generator::Auth);
        assert_eq!(
            s.command(&c).unwrap().display(),
            "mix phx.gen.auth Accounts User users --merge-with-existing-context --live"
        );
        s.options.auth_live = false;
        s.options.hashing = HashingLib::Argon2;
        let a = s.command(&c).unwrap().args;
        assert!(a.ends_with(&["--no-live".into(), "--hashing-lib".into(), "argon2".into()]));
    }

    #[test]
    fn unsupported_options_are_left_out() {
        let mut sup = Supported::default();
        sup.switches.insert(
            "phx.gen.context".into(),
            switch_keys("@switches [binary_id: :boolean, table: :string, web: :string]"),
        );
        let c = Checks {
            supported: Some(&sup),
            ..Checks::default()
        };
        let mut s = live();
        s.options.scope = Scope::None;
        // Phoenix 1.6: no --merge-with-existing-context, no scopes.
        assert_eq!(
            s.command(&c).unwrap().display(),
            "mix phx.gen.live Catalog Item items name:string price:decimal"
        );
    }

    #[test]
    fn switches_of_the_real_phoenix_shape() {
        let src = "  @switches [\n    binary_id: :boolean,\n    table: :string,\n    \
                   merge_with_existing_context: :boolean,\n    no_scope: :boolean\n  ]\n";
        let k = switch_keys(src);
        assert!(k.contains("merge_with_existing_context") && k.contains("no_scope"));
        assert_eq!(k.len(), 4);
    }

    #[test]
    fn names_are_validated() {
        let c = Checks {
            app_module: Some("Shop"),
            ..Checks::default()
        };
        let mut s = live();
        s.context = "catalog".into();
        s.schema = "Catalog".into();
        s.table = "Items".into();
        s.fields.push(Field::new("price", "money"));
        let e = s.command(&c).unwrap_err();
        let fields: Vec<_> = e.iter().map(|e| e.field.clone()).collect();
        assert_eq!(
            fields,
            [SpecField::Context, SpecField::Table, SpecField::Field(2)]
        );
        s.context = "Shop".into();
        assert!(s.errors(&c)[0].message.contains("application's own module"));
        s.context = "Catalog".into();
        assert!(s.errors(&c)[0].message.contains("different name"));
    }

    #[test]
    fn tasks_and_migrations() {
        let c = Checks {
            installers: &["oban.install".to_owned()],
            ..Checks::default()
        };
        let mut s = GenSpec::new(Generator::Task("oban.install".into()));
        s.task_args = "--repo Shop.Repo".into();
        assert_eq!(
            s.command(&c).unwrap().display(),
            "mix oban.install --repo Shop.Repo --yes"
        );
        let mut s = GenSpec::new(Generator::Task("phx.gen.channel".into()));
        s.task_args = "Room".into();
        assert_eq!(s.command(&c).unwrap().display(), "mix phx.gen.channel Room");
        let mut s = GenSpec::new(Generator::Migration);
        s.migration = "add_sku_to_products".into();
        assert_eq!(
            s.command(&c).unwrap().display(),
            "mix ecto.gen.migration add_sku_to_products"
        );
        s.migration = "Add Sku".into();
        assert!(s.command(&c).is_err());
    }

    #[test]
    fn names_and_plurals() {
        assert_eq!(underscore("CatalogItem"), "catalog_item");
        assert_eq!(underscore("Catalog.Item"), "catalog/item");
        assert_eq!(underscore("HTTPClient"), "http_client");
        assert_eq!(default_table("Catalog.Category"), "categories");
        assert_eq!(default_table("Box"), "boxes");
        assert_eq!(default_table("Day"), "days");
        assert_eq!(default_table("LineItem"), "line_items");
        assert_eq!(default_table("bad"), "");
        assert_eq!(
            split_args(r#"a "b c" 'd' e\ f"#).unwrap(),
            ["a", "b c", "d", "e f"]
        );
        assert!(split_args("\"open").is_err());
    }
}
