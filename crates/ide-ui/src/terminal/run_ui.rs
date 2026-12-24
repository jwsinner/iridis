//! The run configuration editor (MX-04; ADR 0414): name, kind (Mix task, IEx session,
//! custom program), command line, working directory and environment.
//!
//! An environment variable is plain (saved) or secret (never saved: its value field is
//! masked and the value is kept for this IDE session only). Names and values that look
//! like credentials ([`ide_mix::run_config::looks_secret`]) are secret until the user
//! unticks it.

use crate::design::{TypeScale as _, radius};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::run_config::{Command, EnvValue, EnvVar, RunConfig, SessionSecrets, looks_secret};

use crate::workspace::split_args;

/// The kind chosen in the form.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mix,
    Iex,
    Custom,
}

struct EnvRow {
    id: usize,
    name: Entity<InputState>,
    value: Entity<InputState>,
    secret: bool,
    /// The user set the secret box (the heuristic no longer changes it).
    chosen: bool,
    _subs: [Subscription; 2],
}

/// See the module docs.
pub struct ConfigForm {
    /// The configuration's name before editing (`None`: new).
    pub replacing: Option<String>,
    name: Entity<InputState>,
    kind: Kind,
    command: Entity<InputState>,
    cwd: Entity<InputState>,
    env: Vec<EnvRow>,
    error: Option<SharedString>,
    next: usize,
}

impl ConfigForm {
    /// A form for `cfg` (or a new configuration); secret values entered earlier in this
    /// session are shown masked.
    pub fn new(
        cfg: Option<&RunConfig>,
        secrets: &SessionSecrets,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |v: &str, ph: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let v = v.to_owned();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(v))
        };
        let (kind, line) = match cfg.map(|c| &c.command) {
            Some(Command::Mix { task, args }) => (Kind::Mix, join(Some(task), args)),
            Some(Command::Iex { args }) => (Kind::Iex, join(None, args)),
            Some(Command::Custom { program, args }) => (Kind::Custom, join(Some(program), args)),
            None => (Kind::Mix, "phx.server".to_owned()),
        };
        let mut form = ConfigForm {
            replacing: cfg.map(|c| c.name.clone()),
            name: input(
                cfg.map_or("", |c| c.name.as_str()),
                "e.g. Phoenix server",
                window,
                cx,
            ),
            kind,
            command: input(&line, "e.g. phx.server", window, cx),
            cwd: input(
                cfg.and_then(|c| c.cwd.as_deref()).unwrap_or(""),
                "project root (or e.g. apps/web)",
                window,
                cx,
            ),
            env: Vec::new(),
            error: None,
            next: 0,
        };
        if let Some(c) = cfg {
            for e in &c.env {
                let (v, secret) = match &e.value {
                    EnvValue::Plain(v) => (v.clone(), false),
                    EnvValue::Secret => (
                        secrets.get(&c.name, &e.name).unwrap_or_default().to_owned(),
                        true,
                    ),
                };
                form.add_row(&e.name, &v, Some(secret), window, cx);
            }
        }
        form
    }

    fn add_row(
        &mut self,
        name: &str,
        value: &str,
        secret: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_secret = secret.unwrap_or(false);
        let n = name.to_owned();
        let v = value.to_owned();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("NAME")
                .default_value(n)
        });
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("value")
                .default_value(v)
                .masked(is_secret)
        });
        let i = self.next;
        self.next += 1;
        let subs = [
            cx.subscribe_in(
                &name,
                window,
                move |this, _, ev: &InputEvent, window, cx| {
                    if let InputEvent::Change = ev {
                        this.guess(i, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &value,
                window,
                move |this, _, ev: &InputEvent, window, cx| {
                    if let InputEvent::Change = ev {
                        this.guess(i, window, cx);
                    }
                },
            ),
        ];
        self.env.push(EnvRow {
            id: i,
            name,
            value,
            secret: is_secret,
            chosen: secret.is_some(),
            _subs: subs,
        });
        cx.notify();
    }

    /// Marks row `i` secret when its name or value looks like a credential, unless the
    /// user chose.
    fn guess(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.env.iter_mut().find(|r| r.id == id) else {
            return;
        };
        if row.chosen {
            return;
        }
        let s = looks_secret(&row.name.read(cx).value(), &row.value.read(cx).value());
        if s != row.secret {
            row.secret = s;
            row.value.update(cx, |v, cx| v.set_masked(s, window, cx));
            cx.notify();
        }
    }

    /// The configuration, and the secret values entered (for this session only), or what
    /// is wrong.
    pub fn build(&self, cx: &App) -> Result<(RunConfig, Vec<(String, String)>), SharedString> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("Give the configuration a name".into());
        }
        let mut words = split_args(self.command.read(cx).value().trim());
        let command = match self.kind {
            Kind::Mix => {
                if words.first().is_some_and(|w| w == "mix") {
                    words.remove(0);
                }
                if words.is_empty() {
                    return Err("Name the Mix task (e.g. phx.server)".into());
                }
                let task = words.remove(0);
                Command::Mix { task, args: words }
            }
            Kind::Iex => Command::Iex {
                args: iex_args(words).map_err(SharedString::from)?,
            },
            Kind::Custom => {
                if words.is_empty() {
                    return Err("Enter the program to run".into());
                }
                let program = words.remove(0);
                Command::Custom {
                    program,
                    args: words,
                }
            }
        };
        let cwd = self.cwd.read(cx).value().trim().to_owned();
        let mut env = Vec::new();
        let mut secrets = Vec::new();
        for r in &self.env {
            let n = r.name.read(cx).value().trim().to_owned();
            let v = r.value.read(cx).value().to_string();
            if n.is_empty() {
                continue;
            }
            if n.contains('=') || n.contains(char::is_whitespace) {
                return Err(format!("`{n}` is not a variable name").into());
            }
            if r.secret {
                if !v.is_empty() {
                    secrets.push((n.clone(), v));
                }
                env.push(EnvVar {
                    name: n,
                    value: EnvValue::Secret,
                });
            } else {
                env.push(EnvVar {
                    name: n,
                    value: EnvValue::Plain(v),
                });
            }
        }
        Ok((
            RunConfig {
                name,
                command,
                cwd: (!cwd.is_empty()).then_some(cwd),
                env,
            },
            secrets,
        ))
    }

    /// Shows `e` under the form.
    pub fn set_error(&mut self, e: SharedString, cx: &mut Context<Self>) {
        self.error = Some(e);
        cx.notify();
    }

    /// The first field, to focus when the dialog opens.
    pub fn first_field(&self) -> Entity<InputState> {
        self.name.clone()
    }
}

/// The words as the form shows them, so that [`split_args`] gives them back exactly
/// (IEX-11): a word with a space, a quote or a backslash, or an empty one, is in double
/// quotes with `"` and `\` escaped.
fn join(head: Option<&String>, args: &[String]) -> String {
    let mut s = String::new();
    for w in head.into_iter().chain(args) {
        if !s.is_empty() {
            s.push(' ');
        }
        if w.is_empty() || w.contains(|c: char| c.is_whitespace() || "'\"\\".contains(c)) {
            s.push('"');
            for c in w.chars() {
                if c == '"' || c == '\\' {
                    s.push('\\');
                }
                s.push(c);
            }
            s.push('"');
        } else {
            s.push_str(w);
        }
    }
    s
}

/// An IEx configuration's arguments from the form's words: what comes after `iex -S mix`
/// (typed with or without that prefix). IEx's own options before `-S mix` (`--sname`,
/// `--dot-iex`, `--erl`) cannot be kept there, since the arguments go after `mix`: they
/// are refused with the way to run them instead of being run as a Mix task (IEX-11).
fn iex_args(mut words: Vec<String>) -> Result<Vec<String>, String> {
    let named = words.first().is_some_and(|w| w == "iex");
    if named {
        words.remove(0);
    }
    let at = words.windows(2).position(|w| w[0] == "-S" && w[1] == "mix");
    let options = match at {
        Some(i) => i,
        None if named && words.first().is_some_and(|w| w.starts_with('-')) => words.len(),
        None => 0,
    };
    if options > 0 {
        let opts = join(None, &words[..options]);
        return Err(format!(
            "Use a Custom configuration for IEx options: program iex, arguments {opts} -S mix … \
             (an IEx configuration's arguments go after mix, so {opts} cannot be kept here)"
        ));
    }
    if let Some(i) = at {
        words.drain(..i + 2);
    }
    Ok(words)
}

impl Render for ConfigForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, border, hover, fg) = (
            theme.muted_foreground,
            theme.danger,
            theme.border,
            theme.list_hover,
            theme.foreground,
        );
        let kind_btn = |id: &'static str, label: &'static str, k: Kind, cx: &mut Context<Self>| {
            let on = self.kind == k;
            div()
                .id(id)
                .px_2()
                .py(px(2.))
                .rounded(radius::SM)
                .border_1()
                .border_color(if on { fg } else { border })
                .text_color(if on { fg } else { muted })
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind = k;
                    cx.notify();
                }))
        };
        let hint = match self.kind {
            Kind::Mix => {
                "mix <task> <arguments>: the task and its arguments, e.g. `phx.server` or `test --stale`"
            }
            Kind::Iex => "iex -S mix <arguments>: empty for the app, or a task, e.g. `phx.server`",
            Kind::Custom => {
                "a program on the toolchain's PATH (or a path in the project) and its arguments; no shell"
            }
        };
        let label = |t: &'static str| div().w(px(104.)).flex_none().text_color(muted).child(t);
        let mut env = div().flex().flex_col().gap_1();
        for r in &self.env {
            let (i, secret) = (r.id, r.secret);
            env = env.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(170.)).child(Input::new(&r.name).small()))
                    .child(div().flex_1().child(Input::new(&r.value).small()))
                    .child(
                        Checkbox::new(("env-secret", i))
                            .label("secret")
                            .checked(secret)
                            .on_click(cx.listener(move |this, on: &bool, window, cx| {
                                if let Some(r) = this.env.iter_mut().find(|r| r.id == i) {
                                    r.secret = *on;
                                    r.chosen = true;
                                    let on = *on;
                                    r.value.update(cx, |v, cx| v.set_masked(on, window, cx));
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(("env-remove", i))
                            .px_1()
                            .cursor_pointer()
                            .text_color(muted)
                            .hover(move |s| s.bg(hover))
                            .child("×")
                            .tooltip(|window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new("Remove the variable")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.env.retain(|r| r.id != i);
                                cx.notify();
                            })),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .text_ui()
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(label("Name"))
                    .child(div().flex_1().child(Input::new(&self.name))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_small()
                    .child(label("Runs"))
                    .child(kind_btn("kind-mix", "Mix task", Kind::Mix, cx))
                    .child(kind_btn(
                        "kind-iex",
                        "IEx session (iex -S mix)",
                        Kind::Iex,
                        cx,
                    ))
                    .child(kind_btn("kind-custom", "Custom program", Kind::Custom, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(label("Command"))
                    .child(div().flex_1().child(Input::new(&self.command))),
            )
            .child(
                div()
                    .pl(px(104.))
                    .text_small()
                    .text_color(muted)
                    .child(hint),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(label("Directory"))
                    .child(div().flex_1().child(Input::new(&self.cwd))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(label("Environment"))
                    .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_small()
                        .text_color(muted)
                        .child(
                            "Set on top of the toolchain's. Secret values are never saved: they \
                         are asked for once per session and kept in memory only.",
                        ),
                ),
            )
            .child(env)
            .child(
                div().flex().child(
                    Button::new("env-add")
                        .label("+ Variable")
                        .small()
                        .outline()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_row("", "", None, window, cx)
                        })),
                ),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_color(danger).child(e))
            })
    }
}

/// The masked inputs of the secret prompt: one per missing variable.
pub struct SecretPrompt {
    pub config: String,
    pub inputs: Vec<(String, Entity<InputState>)>,
}

impl SecretPrompt {
    pub fn new(config: String, names: Vec<String>, window: &mut Window, cx: &mut App) -> Self {
        let inputs = names
            .into_iter()
            .map(|n| {
                let i = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("value")
                        .masked(true)
                });
                (n, i)
            })
            .collect();
        SecretPrompt { config, inputs }
    }
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::{iex_args, join};

    #[test]
    fn command_lines_round_trip() {
        assert_eq!(
            join(Some(&"test".to_owned()), &["--stale".into(), "a b".into()]),
            "test --stale \"a b\""
        );
        assert_eq!(
            crate::workspace::split_args(&join(None, &["x \"y\"".into()])),
            ["x \"y\""]
        );
    }

    /// IEX-11: editing a configuration and saving it unchanged keeps every argument: Windows
    /// paths, apostrophes, backslashes, quotes and empty arguments survive the form's text.
    #[test]
    fn every_argument_survives_the_form_unchanged() {
        let words: Vec<String> = [
            "--dot-iex",
            "my file.exs",
            r"C:\Users\me\.iex.exs",
            "it's",
            r"back\slash",
            "say \"hi\"",
            "",
            "ünï cödé",
            "--erl",
            "+P 1000000 -kernel shell_history enabled",
        ]
        .iter()
        .map(|w| (*w).to_owned())
        .collect();
        let line = join(None, &words);
        assert_eq!(crate::workspace::split_args(&line), words, "{line}");
        let task = "phx.server".to_owned();
        let line = join(Some(&task), &words);
        let back = crate::workspace::split_args(&line);
        assert_eq!(back[0], task);
        assert_eq!(&back[1..], &words[..]);
    }

    /// IEX-11: IEx options typed before `-S mix` cannot be kept by an IEx configuration
    /// (its arguments go after `mix`): the form says so instead of running a mangled
    /// command.
    #[test]
    fn iex_options_before_s_mix_are_refused_with_the_way_out() {
        let w = |s: &str| crate::workspace::split_args(s);
        assert_eq!(iex_args(w("iex -S mix phx.server")), Ok(w("phx.server")));
        assert_eq!(iex_args(w("-S mix phx.server")), Ok(w("phx.server")));
        assert_eq!(
            iex_args(w("phx.server --port 4001")),
            Ok(w("phx.server --port 4001"))
        );
        assert_eq!(iex_args(w("")), Ok(vec![]));
        let err = iex_args(w("iex --sname dev --cookie c -S mix phx.server")).unwrap_err();
        assert!(err.contains("--sname dev --cookie c"), "{err}");
        assert!(err.contains("Custom"), "{err}");
        assert!(iex_args(w("--dot-iex x.exs -S mix")).is_err());
    }
}
