//! The Import from Neovim dialog (V-02): one view through its steps. It asks first (what
//! will run, and the ways that run nothing), runs Neovim or reads a file off the UI thread,
//! shows the report with a checkbox per row, and saves the ticked rows as the import block
//! of keymap.txt (ADRs 0745, 0749).

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, WeakEntity, Window, div, px,
};
use ide_nvim::translate::{Kind, Outcome, Report, Row};
use ide_nvim::{locate, report, run, statics};

use crate::design::ui::Tone;
use crate::design::{self, TypeScale as _, icon, radius, space};
use crate::workspace::Workspace;

type Lucide = gpui_kit::assets::IconName;

/// The dialog's width.
pub const WIDTH: Pixels = px(760.);
/// The report list's height before it scrolls.
const LIST_H: Pixels = px(440.);
/// The paste box's height.
const PASTE_H: Pixels = px(260.);
/// The width of a row's modes column (`nxo`).
const MODES_W: Pixels = px(34.);

/// Neovim and its config, as found on this machine.
#[derive(Clone, Debug, Default)]
struct Found {
    nvim: Option<PathBuf>,
    config: Option<PathBuf>,
    init: Option<PathBuf>,
}

/// A report ready to choose from.
struct Shown {
    report: Report,
    /// keymap.txt now (`None`: no file yet).
    keymap: Option<String>,
    /// Palette labels of the actions in the report.
    labels: HashMap<String, String>,
    show_skipped: bool,
}

enum Phase {
    Looking,
    Consent,
    /// `true` while Neovim runs; `false` for a read without it.
    Running(bool),
    Paste,
    Report(Box<Shown>),
    Saving,
    Failed(String, Vec<String>),
}

/// The dialog's content.
pub struct ImportView {
    ws: WeakEntity<Workspace>,
    phase: Phase,
    found: Found,
    paste: Option<Entity<TextareaState>>,
    vim_on: bool,
    /// Turn Vim mode on with the save (offered when it is off).
    turn_on: bool,
    task: Option<Task<()>>,
}

/// keymap.txt's path.
fn keymap_path() -> Option<PathBuf> {
    crate::paths::data_dir().map(|d| d.join(crate::keymap::FILE))
}

impl ImportView {
    pub fn new(ws: WeakEntity<Workspace>, vim_on: bool, cx: &mut Context<Self>) -> Self {
        let mut this = ImportView {
            ws,
            phase: Phase::Looking,
            found: Found::default(),
            paste: None,
            vim_on,
            turn_on: !vim_on,
            task: None,
        };
        // PATH and the usual install folders: a few file checks, off the UI thread.
        this.task = Some(cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let (nvim, config) = locate::from_env();
                    let init = config.as_deref().and_then(locate::init_file);
                    Found { nvim, config, init }
                })
                .await;
            this.update(cx, |this, cx| {
                this.found = found;
                this.phase = Phase::Consent;
                cx.notify();
            })
            .ok();
        }));
        this
    }

    /// Translates off the UI thread and shows the report. `read` makes the dump (it runs
    /// Neovim or reads a file) and says where it came from.
    fn start(
        &mut self,
        nvim: bool,
        read: impl FnOnce() -> Result<(ide_nvim::Dump, String, Vec<String>), (String, Vec<String>)>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        self.phase = Phase::Running(nvim);
        cx.notify();
        let actions: Vec<&'static str> = cx.all_action_names().to_vec();
        let mac = cfg!(target_os = "macos");
        self.task = Some(cx.spawn(async move |this, cx| {
            let out = cx
                .background_executor()
                .spawn(async move {
                    let keymap = keymap_path().and_then(|p| std::fs::read_to_string(p).ok());
                    read().map(|(dump, source, notes)| {
                        let target = super::AppTarget::new(&actions, keymap.as_deref(), mac);
                        let mut r = ide_nvim::translate(&dump, &target);
                        if !source.is_empty() {
                            r.source = source;
                        }
                        let mut all = notes;
                        all.append(&mut r.notes);
                        r.notes = all;
                        (r, keymap)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                this.phase = match out {
                    Ok((report, keymap)) => {
                        let labels = labels(&report);
                        Phase::Report(Box::new(Shown {
                            report,
                            keymap,
                            labels,
                            show_skipped: false,
                        }))
                    }
                    Err((why, detail)) => Phase::Failed(why, detail),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn run_nvim(&mut self, cx: &mut Context<Self>) {
        let Some(nvim) = self.found.nvim.clone() else {
            return;
        };
        let (config, init) = (self.found.config.clone(), self.found.init.clone());
        self.start(
            true,
            move || {
                let r = run::run(
                    &crate::services::supervisor(),
                    &run::Request::new(nvim, config),
                );
                let notes = r.notes();
                match r.dump {
                    Some(d) => Ok((d, String::new(), notes)),
                    // Nothing came back: read init.lua without running it instead.
                    None => match init.as_deref().map(statics::read_file) {
                        Some(Ok(read)) => {
                            let mut n = notes;
                            n.push(format!(
                                "Neovim gave no mappings, so Iridis read {} without running it instead.",
                                file_name(init.as_deref())
                            ));
                            n.extend(read.notes);
                            Ok((read.dump, static_source(init.as_deref()), n))
                        }
                        _ => Err((
                            r.error
                                .unwrap_or_else(|| "Neovim gave no mappings.".to_owned()),
                            r.stderr,
                        )),
                    },
                }
            },
            cx,
        );
    }

    fn read_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.start(
            false,
            move || match statics::read_file(&path) {
                Ok(read) => Ok((read.dump, static_source(Some(&path)), read.notes)),
                Err(e) => Err((
                    format!("Could not read {}: {e}", path.display()),
                    Vec::new(),
                )),
            },
            cx,
        );
    }

    fn read_pasted(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.paste.as_ref().map(|p| p.read(cx).value().to_string()) else {
            return;
        };
        self.start(
            false,
            move || {
                let read = statics::read_text("pasted config", &text);
                Ok((
                    read.dump,
                    "Pasted config (read without Neovim)".to_owned(),
                    read.notes,
                ))
            },
            cx,
        );
    }

    fn open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| this.read_path(path, cx)).ok();
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Report(shown) = std::mem::replace(&mut self.phase, Phase::Saving) else {
            return;
        };
        cx.notify();
        let block = report::block(&shown.report);
        let existing = shown.keymap.clone();
        let written = shown
            .report
            .rows
            .iter()
            .filter(|r| r.kind == Kind::Mapping && r.on && r.outcome.imports())
            .count();
        let turn_on = self.turn_on && !self.vim_on;
        let ws = self.ws.clone();
        // On the settings writer (ADR 1242): it waits on `settings.lock`, which another
        // Iridis may hold for as long as it likes; no background-executor thread waits.
        let out = crate::settings::in_order(move || {
            let path =
                keymap_path().ok_or_else(|| "There is no app-data folder to save in".to_owned())?;
            write_import(&path, existing, &block)
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let out = out
                .recv()
                .await
                .unwrap_or_else(|_| Err("The settings writer stopped".to_owned()));
            match out {
                Ok(text) => {
                    let lines = crate::keymap::vim_lines(&text);
                    ws.update(cx, |ws, cx| {
                        ws.nvim_import_saved(lines, written, turn_on, cx)
                    })
                    .ok();
                    cx.update(|window, cx| window.close_dialog(cx)).ok();
                }
                Err(e) => {
                    this.update(cx, |this, cx| {
                        this.phase = Phase::Failed(e.to_string(), Vec::new());
                        cx.notify();
                    })
                    .ok();
                }
            }
        }));
    }
}

/// Puts the import's `block` into the keymap at `path` (read again: the file may have
/// changed while the report was open; `existing` if it cannot be read) and writes it.
/// Returns the new text. Blocking file I/O.
fn write_import(
    path: &std::path::Path,
    existing: Option<String>,
    block: &str,
) -> Result<String, String> {
    // Under the settings lock, as every change to the app-data files is (ADR 1188).
    let dir = path.parent().unwrap_or(path);
    crate::settings::with_lock(dir, || write_import_locked(path, existing, block))
}

fn write_import_locked(
    path: &std::path::Path,
    existing: Option<String>,
    block: &str,
) -> Result<String, String> {
    let now = std::fs::read_to_string(path).ok().or(existing);
    let text = report::put_block(now.as_deref(), &crate::keymap::template(), block)?;
    // The safe writer (ADR 1070): a symlinked keymap stays a link.
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-import");
    std::fs::create_dir_all(path.parent().unwrap_or(path))
        .and_then(|()| ide_write::write(path, text.as_bytes(), &OPTS))
        .map_err(|e| {
            format!(
                "Could not write {}: {}",
                path.display(),
                ide_write::describe(&e)
            )
        })?;
    Ok(text)
}

fn file_name(p: Option<&std::path::Path>) -> String {
    p.and_then(|p| p.file_name())
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| "init.lua".to_owned())
}

fn static_source(p: Option<&std::path::Path>) -> String {
    format!("{} (read without Neovim)", file_name(p))
}

/// The palette name of each action the report maps to.
fn labels(r: &Report) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for row in &r.rows {
        if let Outcome::Action { action, visual, .. } = &row.outcome {
            for a in std::iter::once(action).chain(visual.iter()) {
                if !out.contains_key(a) {
                    let full = format!("iridis::{a}");
                    let label = crate::actions::COMMANDS
                        .iter()
                        .find(|c| (c.action)().name() == full)
                        .map(|c| c.name.trim_end_matches('…').to_owned())
                        .unwrap_or_else(|| a.clone());
                    out.insert(a.clone(), label);
                }
            }
        }
    }
    out
}

fn para(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_ui()
        .text_color(design::colors(cx).text_muted)
        .child(text.into())
}

fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    let p = design::colors(cx);
    div()
        .px(space::S1)
        .rounded(radius::XS)
        .bg(p.chip)
        .font_family(cx.theme().mono_font_family.clone())
        .text_small()
        .text_color(p.text)
        .child(text.into())
}

impl ImportView {
    fn consent(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let f = &self.found;
        let card = || {
            div()
                .flex()
                .flex_col()
                .gap(space::S2)
                .p(space::S3)
                .rounded(radius::MD)
                .border_1()
                .border_color(p.border)
        };
        let title = |t: &'static str| {
            div()
                .text_ui()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(t)
        };
        let bullet = |t: &'static str| {
            div()
                .flex()
                .gap(space::S2)
                .text_small()
                .text_color(p.text_muted)
                .child("•")
                .child(div().flex_1().min_w_0().child(t))
        };
        let mut run_card = card().child(title("Run Neovim (recommended)"));
        match &f.nvim {
            Some(nvim) => {
                run_card = run_card
                    .child(para(
                        "Your config runs with its plugins, as when you start Neovim, so mappings that plugins make (LazyVim, Telescope, gitsigns …) come over too. This will run:",
                        cx,
                    ))
                    .child(mono(run::command_line(nvim), cx))
                    .when_some(f.config.as_ref(), |d, c| {
                        d.child(para(format!("with your config in {}", c.display()), cx))
                    })
                    .child(bullet("Downloads are blocked: a plugin that tries to install or update is stopped, and the report says which."))
                    .child(bullet("If anything writes into your config folder, it is put back as it was."))
                    .child(bullet("It gives up after 10 seconds and shows what it found."))
                    .child(
                        div().flex().child(
                            Button::new("nvim-run")
                                .label("Run Neovim")
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| this.run_nvim(cx))),
                        ),
                    );
            }
            None => {
                run_card = run_card.child(para(
                    "Neovim was not found on your PATH or in the usual install folders. Install it (or put nvim on your PATH) and import again for plugin mappings, or read your config without it below.",
                    cx,
                ));
            }
        }
        let mut read_row = div().flex().flex_wrap().gap(space::S2);
        if let Some(init) = f.init.clone() {
            let label: SharedString = format!("Read {}", file_name(Some(&init))).into();
            read_row = read_row.child(
                Button::new("nvim-read")
                    .label(label)
                    .outline()
                    .on_click(cx.listener(move |this, _, _, cx| this.read_path(init.clone(), cx))),
            );
        }
        read_row = read_row
            .child(
                Button::new("nvim-paste")
                    .label("Paste Config…")
                    .outline()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.paste.is_none() {
                            this.paste = Some(cx.new(|cx| {
                                TextareaState::new(window, cx)
                                    .placeholder("Paste init.lua or init.vim here")
                            }));
                        }
                        this.phase = Phase::Paste;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("nvim-open")
                    .label("Open File…")
                    .outline()
                    .on_click(cx.listener(|this, _, window, cx| this.open_file(window, cx))),
            );
        let read_card = card()
            .child(title("Or read your config without running anything"))
            .child(para(
                "Iridis reads vim.keymap.set, map and nnoremap lines, the leader, options and LazyVim keys = { … } from the file and the files it requires. Mappings that plugins make themselves need Neovim.",
                cx,
            ))
            .child(read_row);
        div()
            .flex()
            .flex_col()
            .gap(space::S3)
            .child(para(
                "Bring your Neovim mappings, leader and options to Vim mode. You choose what to keep before anything is saved; the import goes into keymap.txt as one block you can re-import or delete.",
                cx,
            ))
            .child(run_card)
            .child(read_card)
            .child(
                div().flex().justify_end().child(
                    Button::new("nvim-cancel")
                        .label("Cancel")
                        .ghost()
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }

    fn paste_step(&self, cx: &mut Context<Self>) -> Div {
        let mut d = div().flex().flex_col().gap(space::S3).child(para(
            "Paste your init.lua or init.vim. Nothing runs: Iridis reads the text. Files it loads (require) are not pasted with it: open the file from disk to read those too.",
            cx,
        ));
        if let Some(state) = &self.paste {
            d = d.child(Textarea::new(state).h(PASTE_H));
        }
        d.child(
            div()
                .flex()
                .justify_end()
                .gap(space::S2)
                .child(
                    Button::new("nvim-paste-back")
                        .label("Back")
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.phase = Phase::Consent;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("nvim-paste-read")
                        .label("Read Config")
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| this.read_pasted(cx))),
                ),
        )
    }

    fn busy(&self, text: &'static str, cx: &App) -> Div {
        let p = design::colors(cx);
        div()
            .flex()
            .items_center()
            .gap(space::S2)
            .py(space::S6)
            .justify_center()
            .child(Spinner::new().small().color(p.text_muted))
            .child(div().text_ui().text_color(p.text_muted).child(text))
    }

    fn failed(&self, why: &str, detail: &[String], cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let mut d = div().flex().flex_col().gap(space::S3).child(
            design::ui::banner(Tone::Danger, Lucide::CircleAlert, cx)
                .rounded(radius::MD)
                .child(div().flex_1().min_w_0().child(why.to_owned())),
        );
        if !detail.is_empty() {
            d = d
                .child(design::ui::section_label("What Neovim printed", cx))
                .child(
                    div()
                        .id("nvim-stderr")
                        .max_h(PASTE_H)
                        .overflow_y_scroll()
                        .p(space::S2)
                        .rounded(radius::MD)
                        .bg(p.inset)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_small()
                        .text_color(p.text_muted)
                        .children(detail.iter().map(|l| div().child(l.clone()))),
                );
        }
        d.child(
            div().flex().justify_end().gap(space::S2).child(
                Button::new("nvim-failed-back")
                    .label("Back")
                    .outline()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.phase = Phase::Consent;
                        cx.notify();
                    })),
            ),
        )
    }

    fn report_step(&self, shown: &Shown, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let r = &shown.report;
        let (a, k, s) = r.counts();
        type Pick = fn(&Row) -> bool;
        let groups: [(&str, Pick); 3] = [
            ("Leader and options", |r| r.kind != Kind::Mapping),
            ("Mapped to an Iridis action", |r| {
                r.kind == Kind::Mapping && matches!(r.outcome, Outcome::Action { .. })
            }),
            ("Imported as keys", |r| {
                r.kind == Kind::Mapping && matches!(r.outcome, Outcome::Keys { .. })
            }),
        ];
        let mut list = div()
            .id("nvim-report")
            .max_h(LIST_H)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(space::S1)
            .pr(space::S2);
        for (title, pick) in groups {
            let rows: Vec<usize> = (0..r.rows.len()).filter(|i| pick(&r.rows[*i])).collect();
            if rows.is_empty() {
                continue;
            }
            list = list
                .child(
                    div()
                        .pt(space::S2)
                        .child(design::ui::section_label(title, cx)),
                )
                .children(rows.into_iter().map(|i| self.row(i, &r.rows[i], shown, cx)));
        }
        let skipped: Vec<usize> = (0..r.rows.len())
            .filter(|i| r.rows[*i].kind == Kind::Mapping && !r.rows[*i].outcome.imports())
            .collect();
        if !skipped.is_empty() {
            let label: SharedString = if shown.show_skipped {
                format!("Hide the {} skipped", skipped.len()).into()
            } else {
                format!("Show the {} skipped, and why", skipped.len()).into()
            };
            list = list.child(
                div()
                    .pt(space::S2)
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(design::ui::section_label("Skipped", cx))
                    .child(
                        Button::new("nvim-skipped")
                            .label(label)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Phase::Report(s) = &mut this.phase {
                                    s.show_skipped = !s.show_skipped;
                                    cx.notify();
                                }
                            })),
                    ),
            );
            if shown.show_skipped {
                list = list.children(
                    skipped
                        .into_iter()
                        .map(|i| self.row(i, &r.rows[i], shown, cx)),
                );
            }
        }
        if !r.notes.is_empty() {
            list = list
                .child(
                    div()
                        .pt(space::S2)
                        .child(design::ui::section_label("Notes", cx)),
                )
                .children(r.notes.iter().map(|n| {
                    div()
                        .flex()
                        .gap(space::S2)
                        .text_small()
                        .text_color(p.text_muted)
                        .child(Icon::new(Lucide::Info).size(icon::SM).flex_none())
                        .child(div().flex_1().min_w_0().child(n.clone()))
                }));
        }
        let h = &r.hidden;
        let left_out = format!(
            "Not listed: {} of Neovim's own defaults, {} plugin-internal mappings, {} which-key group labels, {} for select or terminal mode, {} options at Neovim's default.",
            h.defaults, h.internal, h.groups, h.other_modes, h.options
        );
        let ticked = r
            .rows
            .iter()
            .filter(|x| x.on && x.outcome.imports())
            .count();
        let save_label: SharedString = if ticked == 0 {
            "Save to keymap.txt".into()
        } else {
            format!("Save {ticked} to keymap.txt").into()
        };
        let replacing = shown
            .keymap
            .as_deref()
            .is_some_and(|t| t.lines().any(|l| l.trim().starts_with(report::BEGIN)));
        div()
            .flex()
            .flex_col()
            .gap(space::S3)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S0_5)
                    .child(div().text_ui().text_color(p.text).child(r.source.clone()))
                    .child(
                        div().text_small().text_color(p.text_muted).child(format!(
                            "{a} mapped to an Iridis action · {k} imported as keys · {s} skipped"
                        )),
                    )
                    .child(div().text_small().text_color(p.text_subtle).child(left_out)),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S3)
                    .pt(space::S2)
                    .border_t_1()
                    .border_color(p.border)
                    .when(!self.vim_on, |d| {
                        d.child(
                            Checkbox::new("nvim-turn-on")
                                .label("Turn on Vim mode")
                                .checked(self.turn_on)
                                .on_click(cx.listener(|this, v: &bool, _, cx| {
                                    this.turn_on = *v;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(div().flex_1().min_w_0().text_small().text_color(p.text_subtle).child(
                        if replacing {
                            "Replaces the last import in keymap.txt; your own lines stay and win."
                        } else {
                            "Goes into keymap.txt as one block; your own lines stay and win."
                        },
                    ))
                    .child(
                        Button::new("nvim-report-cancel")
                            .label("Cancel")
                            .ghost()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("nvim-save")
                            .label(save_label)
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }

    fn row(&self, i: usize, row: &Row, shown: &Shown, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let writes = row.outcome.imports();
        let modes: String = row.modes.iter().map(|m| m.letter()).collect();
        let label = |a: &str| shown.labels.get(a).cloned().unwrap_or_else(|| a.to_owned());
        let (target, approx): (SharedString, Option<&str>) = match &row.outcome {
            Outcome::Action {
                action,
                visual,
                approx,
            } => (
                match visual {
                    Some(v) if v != action => format!("{} (visual: {})", label(action), label(v)),
                    _ => label(action),
                }
                .into(),
                approx.as_deref(),
            ),
            Outcome::Keys { keys, .. } => (keys.clone().into(), None),
            Outcome::Same(why) | Outcome::Skipped(why) => (why.clone().into(), None),
        };
        let lhs: SharedString = match row.kind {
            Kind::Leader => "Leader".into(),
            Kind::Option => format!("{} = {}", row.lhs, row.desc.as_deref().unwrap_or("")).into(),
            Kind::Mapping => row.lhs.clone().into(),
        };
        let keys_target = matches!(row.outcome, Outcome::Keys { .. });
        let mut notes: Vec<(bool, String)> = Vec::new();
        if let Some(a) = approx {
            notes.push((true, format!("Nearest Iridis has: {a}")));
        }
        notes.extend(row.notes.iter().map(|n| (false, n.clone())));
        let main = div()
            .flex()
            .items_center()
            .gap(space::S2)
            .min_w_0()
            .child(
                div()
                    .w(MODES_W)
                    .flex_none()
                    .text_caption()
                    .text_color(p.text_subtle)
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(modes),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_small()
                    .text_color(if writes { p.text } else { p.text_muted })
                    .child(lhs),
            )
            .child(
                Icon::new(if writes {
                    Lucide::ArrowRight
                } else {
                    Lucide::Minus
                })
                .size(icon::XS)
                .flex_none()
                .text_color(p.text_subtle),
            )
            .child(
                div()
                    .flex_none()
                    .when(keys_target, |d| {
                        d.font_family(cx.theme().mono_font_family.clone())
                    })
                    .text_small()
                    .text_color(if writes { p.text } else { p.text_muted })
                    .when(approx.is_some(), |d| d.child("≈ "))
                    .child(target),
            )
            .when_some(
                row.desc.as_ref().filter(|_| row.kind == Kind::Mapping),
                |d, desc| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(desc.clone()),
                    )
                },
            )
            .when(row.kind != Kind::Mapping || row.desc.is_none(), |d| {
                d.child(design::ui::spacer())
            })
            .child(
                div()
                    .flex_none()
                    .text_caption()
                    .text_color(p.text_subtle)
                    .child(row.from.clone()),
            );
        div()
            .flex()
            .gap(space::S2)
            .px(space::S2)
            .py(space::S0_5)
            .rounded(radius::SM)
            .hover(move |s| s.bg(p.hover))
            .child(
                div().pt(space::S0_5).child(
                    Checkbox::new(("nvim-row", i))
                        .small()
                        .checked(row.on && writes)
                        .disabled(!writes)
                        .on_click(cx.listener(move |this, v: &bool, _, cx| {
                            if let Phase::Report(s) = &mut this.phase
                                && let Some(r) = s.report.rows.get_mut(i)
                            {
                                r.on = *v;
                                cx.notify();
                            }
                        })),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(main)
                    .children(notes.into_iter().map(|(near, n)| {
                        div()
                            .pl(MODES_W)
                            .ml(space::S2)
                            .text_caption()
                            .text_color(if near { p.warning } else { p.text_subtle })
                            .child(n)
                    })),
            )
    }
}

impl Render for ImportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.phase {
            Phase::Looking => self.busy("Looking for Neovim…", cx),
            Phase::Consent => self.consent(cx),
            Phase::Running(true) => self.busy(
                "Running Neovim with your config (it gets up to 10 seconds)…",
                cx,
            ),
            Phase::Running(false) => self.busy("Reading your config…", cx),
            Phase::Paste => self.paste_step(cx),
            Phase::Saving => self.busy("Saving keymap.txt…", cx),
            Phase::Failed(why, detail) => {
                let (why, detail) = (why.clone(), detail.clone());
                self.failed(&why, &detail, cx)
            }
            Phase::Report(_) => {
                // Borrow the report for the render only.
                let Phase::Report(shown) = std::mem::replace(&mut self.phase, Phase::Saving) else {
                    unreachable!()
                };
                let d = self.report_step(&shown, cx);
                self.phase = Phase::Report(shown);
                d
            }
        };
        div().flex().flex_col().text_ui().child(body)
    }
}

#[cfg(test)]
mod lock_tests {
    /// Hardening Q (finding 9): the import's read-modify-write of `keymap.txt` takes
    /// `settings.lock`, as every settings change does. Another writer (another Iridis's
    /// import) holds the lock, read the file and writes its own line after. On main the
    /// import did not wait, so whichever wrote last dropped the other's change.
    #[test]
    fn the_keymap_import_waits_for_the_settings_lock() {
        let d = std::env::temp_dir().join(format!("hq-keymap-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join(crate::keymap::FILE);
        std::fs::write(&path, "iridis-keymap 1\n# keymap\n").unwrap();
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(d.join("settings.lock"))
            .unwrap();
        lock.lock().unwrap();
        let p = path.clone();
        let import =
            std::thread::spawn(move || super::write_import(&p, None, "vim n ; Iridis: Palette\n"));
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::fs::write(
            &path,
            "iridis-keymap 1\n# keymap\nctrl-k ctrl-x Iridis: Quit\n",
        )
        .unwrap();
        drop(lock);
        import.join().unwrap().unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.contains("ctrl-k ctrl-x Iridis: Quit"),
            "the other change was lost:\n{after}"
        );
        assert!(
            after.contains("vim n ; Iridis: Palette"),
            "the import was lost:\n{after}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
