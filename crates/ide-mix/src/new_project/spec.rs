//! What the user chose: template, options, names, location and packages, and the plan
//! made from it: the exact command lines, the dependencies the planner adds afterwards,
//! and the folder that results (ADR 0480).
//!
//! Flags come from a table checked against the generators' own option parsers
//! (`phx_new` 1.8.19, `igniter_new` 0.5.35, Mix 1.20) and, at run time, against the
//! installed archive's `mix help` text ([`super::archives::help_flags`]): an option the
//! installed version does not list is not offered.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::names::{self, NameError};

/// Which generator builds the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `mix new` (Elixir itself).
    Mix,
    /// `mix phx.new` (the `phx_new` archive).
    Phoenix,
}

/// `mix new`'s options.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MixOptions {
    /// `--sup`: an application callback and a supervision tree.
    pub sup: bool,
    /// `--umbrella`.
    pub umbrella: bool,
}

/// `phx.new --database`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Database {
    /// `postgres` (the generator's default; the flag is still passed so the command says it).
    #[default]
    Postgres,
    /// `mysql`.
    MySql,
    /// `mssql`.
    MsSql,
    /// `sqlite3`.
    Sqlite3,
    /// `--no-ecto`.
    None,
}

impl Database {
    /// Every choice, in the order the wizard lists them.
    pub const ALL: [Database; 5] = [
        Database::Postgres,
        Database::MySql,
        Database::Sqlite3,
        Database::MsSql,
        Database::None,
    ];

    /// The `--database` value, `None` for no Ecto.
    pub fn flag_value(self) -> Option<&'static str> {
        match self {
            Self::Postgres => Some("postgres"),
            Self::MySql => Some("mysql"),
            Self::MsSql => Some("mssql"),
            Self::Sqlite3 => Some("sqlite3"),
            Self::None => None,
        }
    }

    /// The label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::MsSql => "SQL Server",
            Self::Sqlite3 => "SQLite",
            Self::None => "None (no Ecto)",
        }
    }
}

/// `phx.new --adapter`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Adapter {
    /// `bandit` (the default since Phoenix 1.7.11).
    #[default]
    Bandit,
    /// `cowboy`.
    Cowboy,
}

/// `phx.new`'s options. Defaults are the generator's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhoenixOptions {
    /// `--database` / `--no-ecto`.
    pub database: Database,
    /// `--adapter`.
    pub adapter: Adapter,
    /// `--no-html` when false (LiveView goes with it).
    pub html: bool,
    /// `--no-live` when false.
    pub live: bool,
    /// `--no-tailwind` when false.
    pub tailwind: bool,
    /// `--no-esbuild` when false.
    pub esbuild: bool,
    /// `--no-mailer` when false.
    pub mailer: bool,
    /// `--no-dashboard` when false.
    pub dashboard: bool,
    /// `--no-gettext` when false.
    pub gettext: bool,
    /// `--binary-id`.
    pub binary_id: bool,
    /// `--umbrella`.
    pub umbrella: bool,
    /// `--no-agents-md` when false.
    pub agents_md: bool,
}

impl Default for PhoenixOptions {
    fn default() -> Self {
        Self {
            database: Database::Postgres,
            adapter: Adapter::Bandit,
            html: true,
            live: true,
            tailwind: true,
            esbuild: true,
            mailer: true,
            dashboard: true,
            gettext: true,
            binary_id: false,
            umbrella: false,
            agents_md: true,
        }
    }
}

/// A package the user picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    /// Hex package name.
    pub name: String,
    /// The requirement a plain dependency gets (`~> 2.19`, from the latest release).
    pub requirement: Option<String>,
    /// `Some(true)`: its latest release depends on `igniter`, so `mix <name>.install`
    /// exists (ADR 0482). `None`: not known yet.
    pub installer: Option<bool>,
    /// `only:` environments of a plain dependency (empty: all).
    pub only: Vec<String>,
    /// False adds `runtime: false` to a plain dependency.
    pub runtime: bool,
}

impl Package {
    /// A package with nothing known yet (all environments, runtime).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            requirement: None,
            installer: None,
            only: Vec::new(),
            runtime: true,
        }
    }
}

/// Everything the wizard asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    /// The generator.
    pub kind: Kind,
    /// `mix new` options (used when `kind` is [`Kind::Mix`]).
    pub mix: MixOptions,
    /// `phx.new` options (used when `kind` is [`Kind::Phoenix`]).
    pub phoenix: PhoenixOptions,
    /// The application name (and folder name).
    pub app: String,
    /// The base module; `None` for the default (`Macro.camelize(app)`).
    pub module: Option<String>,
    /// The folder the project is created in.
    pub location: PathBuf,
    /// Packages to add.
    pub packages: Vec<Package>,
    /// Run Igniter installers of packages that have one (`mix igniter.new --install`).
    pub installers: bool,
}

impl Spec {
    /// A new spec with the generator's defaults.
    pub fn new(kind: Kind, app: impl Into<String>, location: impl Into<PathBuf>) -> Self {
        Self {
            kind,
            mix: MixOptions::default(),
            phoenix: PhoenixOptions::default(),
            app: app.into(),
            module: None,
            location: location.into(),
            packages: Vec::new(),
            installers: true,
        }
    }

    /// The base module (given or default).
    pub fn module_name(&self) -> String {
        self.module
            .clone()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| names::camelize(&self.app))
    }

    /// Umbrella project?
    pub fn umbrella(&self) -> bool {
        match self.kind {
            Kind::Mix => self.mix.umbrella,
            Kind::Phoenix => self.phoenix.umbrella,
        }
    }

    /// The folder the generator creates: `<app>`, or `<app>_umbrella` for a Phoenix
    /// umbrella.
    pub fn folder(&self) -> String {
        if self.kind == Kind::Phoenix && self.phoenix.umbrella {
            format!("{}_umbrella", self.app)
        } else {
            self.app.clone()
        }
    }

    /// `location/folder`.
    pub fn target(&self) -> PathBuf {
        self.location.join(self.folder())
    }

    /// Name errors (app, module), checked like the generator will.
    pub fn validate_names(&self) -> (Result<(), NameError>, Result<(), NameError>) {
        let app = names::validate_app(&self.app);
        let module = names::validate_module(&self.module_name(), self.kind == Kind::Phoenix)
            .and_then(|()| {
                if self.kind == Kind::Phoenix {
                    // The web namespace must be free too (`MyAppWeb`).
                    names::validate_module(&format!("{}Web", self.module_name()), true)
                } else {
                    Ok(())
                }
            });
        (app, module)
    }

    /// Packages the Igniter run installs (installer known and wanted; never in umbrellas,
    /// which `igniter.new` refuses).
    pub fn installer_packages(&self) -> Vec<&Package> {
        if !self.installers || self.umbrella() {
            return Vec::new();
        }
        self.packages
            .iter()
            .filter(|p| p.installer == Some(true))
            .collect()
    }
}

/// A Mix archive a generator needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ArchiveName {
    /// `phx_new` (`mix phx.new`).
    PhxNew,
    /// `igniter_new` (`mix igniter.new`).
    IgniterNew,
}

impl ArchiveName {
    /// The Hex package and archive name.
    pub fn package(self) -> &'static str {
        match self {
            Self::PhxNew => "phx_new",
            Self::IgniterNew => "igniter_new",
        }
    }

    /// The Mix task it provides.
    pub fn task(self) -> &'static str {
        match self {
            Self::PhxNew => "phx.new",
            Self::IgniterNew => "igniter.new",
        }
    }

    /// The version this table was checked against (installed when Hex cannot be asked
    /// for the latest).
    pub fn tested_version(self) -> &'static str {
        match self {
            Self::PhxNew => "1.8.19",
            Self::IgniterNew => "0.5.35",
        }
    }
}

/// One `mix` command line: the program is the toolchain's `mix` (`mix.bat` on Windows),
/// the arguments are exactly these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixCommand {
    /// Arguments after `mix`.
    pub args: Vec<String>,
}

impl MixCommand {
    fn new<I: IntoIterator<Item = S>, S: Into<String>>(args: I) -> Self {
        Self {
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    /// The command as shown: `mix` and the arguments, quoted for a shell (POSIX shells,
    /// PowerShell and cmd.exe read it the same). `--key=value with spaces` is shown as
    /// `--key="value with spaces"`, the form Igniter's documentation uses.
    pub fn display(&self) -> String {
        let mut s = String::from("mix");
        for a in &self.args {
            s.push(' ');
            s.push_str(&quote(a));
        }
        s
    }
}

fn plain(a: &str) -> bool {
    !a.is_empty()
        && a.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./:=,@+~".contains(&b))
}

fn quote(a: &str) -> String {
    if plain(a) {
        return a.to_owned();
    }
    if let (true, Some(eq)) = (a.starts_with("--"), a.find('=')) {
        let (k, v) = a.split_at(eq + 1);
        if plain(k) {
            return format!("{k}{}", dquote(v));
        }
    }
    dquote(a)
}

fn dquote(v: &str) -> String {
    let mut s = String::with_capacity(v.len() + 2);
    s.push('"');
    for c in v.chars() {
        if c == '"' || c == '\\' {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('"');
    s
}

/// A plain dependency the planner adds after the generator ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlainDep {
    /// Hex package (also the app name).
    pub name: String,
    /// Requirement.
    pub requirement: String,
    /// `only:` environments (empty: all).
    pub only: Vec<String>,
    /// False adds `runtime: false`.
    pub runtime: bool,
}

/// What Create runs, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The archive the generator needs (`None` for `mix new`).
    pub archive: Option<ArchiveName>,
    /// The generator's command line; it runs in the staging folder.
    pub generate: MixCommand,
    /// Dependencies the edit planner adds to the generated `mix.exs` before the folder is
    /// moved into place.
    pub plain_deps: Vec<PlainDep>,
    /// The folder the generator creates (in staging), then moved to [`Plan::target`].
    pub folder: String,
    /// Where the project ends up.
    pub target: PathBuf,
    /// Run `mix deps.get` in the opened project: dependencies were declared and the
    /// generator did not fetch them.
    pub fetch_after_open: bool,
    /// Flags left out because the installed generator does not list them.
    pub dropped: Vec<String>,
}

/// Why no plan could be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    /// The app name.
    App(NameError),
    /// The module name.
    Module(NameError),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::App(e) => write!(f, "Name: {e}"),
            Self::Module(e) => write!(f, "Module: {e}"),
        }
    }
}

/// Flags the installed generators list in `mix help` (`None`: not read; every table flag
/// is used).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Supported {
    /// `mix help phx.new`.
    pub phx_new: Option<BTreeSet<String>>,
    /// `mix help igniter.new`.
    pub igniter_new: Option<BTreeSet<String>>,
}

impl Supported {
    fn allows(set: &Option<BTreeSet<String>>, flag: &str) -> bool {
        set.as_ref().is_none_or(|s| s.contains(flag))
    }

    /// Whether `phx.new` lists `flag` (`--no-tailwind`, `--database`); `true` when unknown.
    pub fn phx(&self, flag: &str) -> bool {
        Self::allows(&self.phx_new, flag)
    }
}

/// `phx.new`'s flags for `o` (without the path), in the order its help lists them.
/// `--no-install` and `--no-version-check` are added by [`plan`] where they apply.
pub fn phoenix_flags(o: &PhoenixOptions) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    if o.umbrella {
        v.push("--umbrella".into());
    }
    match o.database.flag_value() {
        Some(db) => {
            v.push("--database".into());
            v.push(db.into());
        }
        None => v.push("--no-ecto".into()),
    }
    if o.adapter == Adapter::Cowboy {
        v.push("--adapter".into());
        v.push("cowboy".into());
    }
    if !o.dashboard {
        v.push("--no-dashboard".into());
    }
    if !o.esbuild && !o.tailwind {
        v.push("--no-assets".into());
    } else {
        if !o.esbuild {
            v.push("--no-esbuild".into());
        }
        if !o.tailwind {
            v.push("--no-tailwind".into());
        }
    }
    if !o.gettext {
        v.push("--no-gettext".into());
    }
    if !o.html {
        v.push("--no-html".into());
    } else if !o.live {
        v.push("--no-live".into());
    }
    if !o.mailer {
        v.push("--no-mailer".into());
    }
    if o.binary_id && o.database != Database::None {
        v.push("--binary-id".into());
    }
    if !o.agents_md {
        v.push("--no-agents-md".into());
    }
    v
}

/// Drops flags (and their values) the installed `phx.new` does not list.
fn filter_phx(flags: Vec<String>, sup: &Supported, dropped: &mut Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(flags.len());
    let mut it = flags.into_iter().peekable();
    while let Some(f) = it.next() {
        let takes_value = matches!(f.as_str(), "--database" | "--adapter" | "--module");
        let value = if takes_value { it.next() } else { None };
        if sup.phx(&f) {
            out.push(f);
            out.extend(value);
        } else {
            dropped.push(f);
        }
    }
    out
}

/// The plan for `spec`. `sup` limits flags to what the installed generators list.
pub fn plan(spec: &Spec, sup: &Supported) -> Result<Plan, PlanError> {
    let (app, module) = spec.validate_names();
    app.map_err(PlanError::App)?;
    module.map_err(PlanError::Module)?;
    let module_flag = spec
        .module
        .as_ref()
        .filter(|m| !m.is_empty() && **m != names::camelize(&spec.app))
        .cloned();
    let installs: Vec<&Package> = spec.installer_packages();
    let plain_deps: Vec<PlainDep> = if spec.umbrella() {
        // An umbrella's root `mix.exs` holds no app's dependencies; packages are added to
        // an app afterwards (the wizard disables them).
        Vec::new()
    } else {
        spec.packages
            .iter()
            .filter(|p| !installs.iter().any(|i| i.name == p.name))
            .map(|p| PlainDep {
                name: p.name.clone(),
                requirement: p.requirement.clone().unwrap_or_else(|| ">= 0.0.0".into()),
                only: p.only.clone(),
                runtime: p.runtime,
            })
            .collect()
    };
    let mut dropped = Vec::new();
    let (archive, generate, generator_fetches) = if !installs.is_empty() {
        let list = installs
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let mut args: Vec<String> = vec!["igniter.new".into(), spec.app.clone()];
        if let Some(m) = &module_flag {
            args.push("--module".into());
            args.push(m.clone());
        }
        match spec.kind {
            Kind::Mix => {
                if spec.mix.sup {
                    args.push("--sup".into());
                }
            }
            Kind::Phoenix => {
                let mut with = filter_phx(phoenix_flags(&spec.phoenix), sup, &mut dropped);
                if sup.phx("--no-version-check") {
                    with.push("--no-version-check".into());
                }
                args.push("--with".into());
                args.push("phx.new".into());
                if !with.is_empty() {
                    args.push(format!("--with-args={}", with.join(" ")));
                }
            }
        }
        args.push("--install".into());
        args.push(list);
        args.push("--yes".into());
        if Supported::allows(&sup.igniter_new, "--no-installer-version-check") {
            args.push("--no-installer-version-check".into());
        }
        // Igniter fetches and compiles the dependencies itself (it must, to run the
        // installers); phx.new under it also runs `--install`.
        (Some(ArchiveName::IgniterNew), MixCommand::new(args), true)
    } else {
        match spec.kind {
            Kind::Mix => {
                let mut args: Vec<String> = vec!["new".into(), spec.app.clone()];
                if let Some(m) = &module_flag {
                    args.push("--module".into());
                    args.push(m.clone());
                }
                if spec.mix.sup && !spec.mix.umbrella {
                    args.push("--sup".into());
                }
                if spec.mix.umbrella {
                    args.push("--umbrella".into());
                }
                (None, MixCommand::new(args), false)
            }
            Kind::Phoenix => {
                let mut args: Vec<String> = vec!["phx.new".into(), spec.app.clone()];
                if let Some(m) = &module_flag {
                    args.push("--module".into());
                    args.push(m.clone());
                }
                args.extend(filter_phx(phoenix_flags(&spec.phoenix), sup, &mut dropped));
                // Dependencies are fetched in the opened project through the job queue
                // (ADR 0485), not by the generator's prompt.
                args.push("--no-install".into());
                if sup.phx("--no-version-check") {
                    args.push("--no-version-check".into());
                }
                (Some(ArchiveName::PhxNew), MixCommand::new(args), false)
            }
        }
    };
    let declares_deps = spec.kind == Kind::Phoenix || !plain_deps.is_empty();
    Ok(Plan {
        archive,
        generate,
        fetch_after_open: !plain_deps.is_empty() || (declares_deps && !generator_fetches),
        plain_deps,
        folder: spec.folder(),
        target: spec.target(),
        dropped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(kind: Kind) -> Spec {
        Spec::new(kind, "demo", "/work")
    }

    fn pkg(name: &str, installer: Option<bool>) -> Package {
        Package {
            requirement: Some("~> 1.0".into()),
            installer,
            ..Package::new(name)
        }
    }

    #[test]
    fn mix_new_flags() {
        let mut s = spec(Kind::Mix);
        let p = plan(&s, &Supported::default()).unwrap();
        assert_eq!(p.generate.display(), "mix new demo");
        assert_eq!(p.archive, None);
        assert!(!p.fetch_after_open);
        s.mix.sup = true;
        s.module = Some("Acme.Demo".into());
        let p = plan(&s, &Supported::default()).unwrap();
        assert_eq!(
            p.generate.display(),
            "mix new demo --module Acme.Demo --sup"
        );
        // The default module is not passed.
        s.module = Some("Demo".into());
        s.mix.umbrella = true;
        let p = plan(&s, &Supported::default()).unwrap();
        assert_eq!(p.generate.display(), "mix new demo --umbrella");
        assert_eq!(p.target, PathBuf::from("/work/demo"));
    }

    #[test]
    fn phoenix_flags_and_defaults() {
        let mut s = spec(Kind::Phoenix);
        let p = plan(&s, &Supported::default()).unwrap();
        assert_eq!(
            p.generate.display(),
            "mix phx.new demo --database postgres --no-install --no-version-check"
        );
        assert_eq!(p.archive, Some(ArchiveName::PhxNew));
        assert!(p.fetch_after_open);
        s.phoenix = PhoenixOptions {
            database: Database::None,
            adapter: Adapter::Cowboy,
            html: true,
            live: false,
            tailwind: false,
            esbuild: false,
            mailer: false,
            dashboard: false,
            gettext: false,
            binary_id: true,
            umbrella: true,
            agents_md: false,
        };
        let p = plan(&s, &Supported::default()).unwrap();
        assert_eq!(
            p.generate.args[2..],
            [
                "--umbrella",
                "--no-ecto",
                "--adapter",
                "cowboy",
                "--no-dashboard",
                "--no-assets",
                "--no-gettext",
                "--no-live",
                "--no-mailer",
                "--no-agents-md",
                "--no-install",
                "--no-version-check"
            ]
        );
        assert_eq!(p.folder, "demo_umbrella");
        // --no-html implies no LiveView: only --no-html is passed.
        s.phoenix.html = false;
        let p = plan(&s, &Supported::default()).unwrap();
        assert!(p.generate.args.contains(&"--no-html".to_string()));
        assert!(!p.generate.args.contains(&"--no-live".to_string()));
    }

    #[test]
    fn flags_the_installed_version_lacks_are_dropped() {
        let s = Spec {
            phoenix: PhoenixOptions {
                agents_md: false,
                adapter: Adapter::Cowboy,
                ..PhoenixOptions::default()
            },
            ..spec(Kind::Phoenix)
        };
        let sup = Supported {
            phx_new: Some(
                ["--database", "--no-install", "--umbrella"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
            ),
            igniter_new: None,
        };
        let p = plan(&s, &sup).unwrap();
        assert_eq!(
            p.generate.display(),
            "mix phx.new demo --database postgres --no-install"
        );
        assert_eq!(p.dropped, ["--adapter", "--no-agents-md"]);
    }

    #[test]
    fn installers_go_through_igniter_and_the_rest_through_the_planner() {
        let mut s = spec(Kind::Phoenix);
        s.packages = vec![
            pkg("oban", Some(true)),
            pkg("req", Some(false)),
            pkg("x", None),
        ];
        s.phoenix.mailer = false;
        let p = plan(&s, &Supported::default()).unwrap();
        assert_eq!(p.archive, Some(ArchiveName::IgniterNew));
        assert_eq!(
            p.generate.display(),
            "mix igniter.new demo --with phx.new \
             --with-args=\"--database postgres --no-mailer --no-version-check\" \
             --install oban --yes --no-installer-version-check"
        );
        assert_eq!(
            p.plain_deps
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>(),
            ["req", "x"]
        );
        assert!(p.fetch_after_open);
        // Only installers: Igniter fetched everything.
        s.packages.truncate(1);
        assert!(!plan(&s, &Supported::default()).unwrap().fetch_after_open);
        // Installers off: plain phx.new and planner deps.
        s.installers = false;
        let p = plan(&s, &Supported::default()).unwrap();
        assert_eq!(p.archive, Some(ArchiveName::PhxNew));
        assert_eq!(p.plain_deps.len(), 1);
        // Mix template with an installer.
        let mut m = spec(Kind::Mix);
        m.mix.sup = true;
        m.packages = vec![pkg("oban", Some(true))];
        assert_eq!(
            plan(&m, &Supported::default()).unwrap().generate.display(),
            "mix igniter.new demo --sup --install oban --yes --no-installer-version-check"
        );
        // Umbrellas: Igniter refuses them, and packages are not added at the root.
        m.mix.umbrella = true;
        let p = plan(&m, &Supported::default()).unwrap();
        assert_eq!(p.generate.display(), "mix new demo --umbrella");
        assert!(p.plain_deps.is_empty());
    }

    #[test]
    fn names_are_checked_before_a_plan() {
        let mut s = spec(Kind::Phoenix);
        s.app = "string".into();
        assert!(matches!(
            plan(&s, &Supported::default()),
            Err(PlanError::Module(NameError::ModuleTaken(_)))
        ));
        s.app = "My-App".into();
        assert!(matches!(
            plan(&s, &Supported::default()),
            Err(PlanError::App(NameError::AppFormat))
        ));
    }

    #[test]
    fn display_quotes_only_what_needs_it() {
        let c = MixCommand::new(["a b", "--k=v w", "x\"y", "--ok=1,2", ""]);
        assert_eq!(c.display(), r#"mix "a b" --k="v w" "x\"y" --ok=1,2 """#);
    }
}
