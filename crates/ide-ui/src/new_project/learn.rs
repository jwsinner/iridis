//! New Project's "Learn Elixir" template (N-01; ADR 0690): a card below the generators,
//! one option (the Phoenix exercise), and a preview that says no command runs. Create
//! writes the embedded project ([`ide_mix::new_project::learn::write`]) on a worker, then
//! the workspace trusts and opens it like any new project and shows the README and the
//! first exercise.

use std::path::PathBuf;
use std::time::Instant;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::FluentBuilder as _;
// No tests in this file, so the glob (which brings GPUI's `test` macro) is fine.
use gpui_kit::*;
use ide_mix::new_project::learn::{self, Options};

use super::{NewProjectEvent, NewProjectView, Run, TREE_INDENT, hint, mono, section};
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

/// The name the Learn template suggests in place of the wizard's default.
const LEARN_APP: &str = "learn_elixir";
/// The wizard's own default name (replaced when Learn is picked).
const DEFAULT_APP: &str = "my_app";

impl NewProjectView {
    /// The Phoenix exercise is on: the user's choice, else on when Hex and Rebar3 are
    /// installed (it needs both; without them it would block Create).
    pub(super) fn learn_options(&self) -> Options {
        let installed = self
            .env
            .as_ref()
            .is_some_and(|e| e.archives.has_hex() && e.rebar);
        Options {
            phoenix: self.learn_phoenix.unwrap_or(installed),
        }
    }

    /// Picks (or leaves) the Learn template.
    pub(super) fn set_learn(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.learn == on {
            return;
        }
        self.learn = on;
        let name = self.name.read(cx).value().trim().to_owned();
        let swap = match on {
            true if name == DEFAULT_APP => Some(LEARN_APP),
            false if name == LEARN_APP => Some(DEFAULT_APP),
            _ => None,
        };
        if let Some(n) = swap {
            self.name.update(cx, |s, cx| s.set_value(n, window, cx));
            self.name_changed(window, cx);
        }
        self.schedule_target_check(cx);
        cx.notify();
    }

    /// The Learn card, full width under the generator cards.
    pub(super) fn render_learn_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let on = self.learn;
        div()
            .id("np-kind-learn")
            .role(Role::RadioButton)
            .aria_label("Learn Elixir")
            .flex()
            .items_start()
            .gap(space::S3)
            .p(space::S3)
            .rounded(radius::LG)
            .border_1()
            .border_color(if on { p.accent } else { p.border_strong })
            .when(on, |d| d.bg(p.selected_inactive))
            .when(!on, |d| d.hover(move |s| s.bg(p.hover)))
            .cursor_pointer()
            .child(
                div()
                    .size(size::ICON_BUTTON)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius::MD)
                    .bg(p.info_tint)
                    .text_color(p.accent)
                    .child(Icon::new(gpui_kit::assets::IconName::GraduationCap).size(icon::MD)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S0_5)
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S2)
                            .child(
                                div()
                                    .text_ui()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Learn Elixir"),
                            )
                            .child(ui::badge("New to Elixir?", None, cx)),
                    )
                    .child(div().text_small().text_color(p.text_muted).child(
                        "Short exercises as failing tests: pattern matching, pipes, maps and \
                         structs, with, a GenServer. The test cockpit counts what you solved.",
                    )),
            )
            .on_click(cx.listener(|this, _, window, cx| this.set_learn(true, window, cx)))
            .test_support()
            .into_any_element()
    }

    /// The Learn template's one option.
    pub(super) fn render_learn_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let opts = self.learn_options();
        let weak = cx.entity().downgrade();
        let exercises = learn::exercises(opts).count();
        section("Options", cx)
            .child(
                Checkbox::new("np-learn-phoenix")
                    .label("Phoenix route exercise")
                    .checked(opts.phoenix)
                    .on_click(move |v: &bool, _, cx| {
                        let v = *v;
                        weak.update(cx, |this, cx| {
                            this.learn_phoenix = Some(v);
                            cx.notify();
                        })
                        .ok();
                    }),
            )
            .child(hint(
                if opts.phoenix {
                    "Adds Phoenix as a dependency, fetched from hex.pm once the project opens."
                } else {
                    "Without it, the project needs nothing but Elixir and works offline."
                },
                cx,
            ))
            .child(hint(format!("{exercises} exercises"), cx))
            .into_any_element()
    }

    /// The Learn template's preview: what Create does, and the files.
    pub(super) fn render_learn_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let spec = self.spec(cx);
        let opts = self.learn_options();
        let target = spec.target();
        let mut steps: Vec<(SharedString, bool, Option<String>)> = vec![
            (
                "Write the project's files".into(),
                false,
                Some(format!(
                    "No command runs: Iridis writes them into a staging folder beside {}, \
                     then moves it into place",
                    target.display()
                )),
            ),
            (
                format!("Trust and open {}", target.display()).into(),
                false,
                None,
            ),
        ];
        if opts.phoenix {
            steps.push((
                "mix deps.get".into(),
                true,
                Some("Fetches Phoenix from hex.pm, through the job queue (Run dock)".into()),
            ));
        }
        steps.push((
            "Open README.md and the first exercise".into(),
            false,
            Some("Then Run All Tests: the cockpit shows each exercise and your progress".into()),
        ));
        let mut cmds = div().flex().flex_col().gap(space::S2);
        for (i, (text, code, note)) in steps.into_iter().enumerate() {
            cmds = cmds.child(
                div()
                    .flex()
                    .gap(space::S2)
                    .child(
                        div()
                            .flex_none()
                            .size(size::ICON_BUTTON_SM)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(radius::FULL)
                            .bg(p.chip)
                            .text_caption()
                            .text_color(p.text_muted)
                            .child(format!("{}", i + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(space::S0_5)
                            .child(if code {
                                mono(text, cx)
                                    .px(space::S2)
                                    .py(space::S1)
                                    .rounded(radius::SM)
                                    .bg(p.inset)
                                    .border_1()
                                    .border_color(p.border)
                            } else {
                                div().text_ui().child(text)
                            })
                            .children(note.map(|n| hint(n, cx))),
                    ),
            );
        }
        let app = spec.app.clone();
        let paths = learn::tree(&app, opts);
        let mut files = tree_box(cx).child(
            div()
                .flex()
                .gap(space::S1)
                .items_center()
                .child(
                    Icon::new(IconName::FolderOpen)
                        .size(icon::XS)
                        .text_color(p.text_muted),
                )
                .child(format!("{}/", spec.folder())),
        );
        for (depth, name, dir) in ide_mix::new_project::tree::display_lines(&paths) {
            files = files.child(
                div()
                    .pl(rems(TREE_INDENT * (depth as f32 + 1.)))
                    .flex()
                    .gap(space::S1)
                    .items_center()
                    .child(
                        Icon::new(if dir {
                            IconName::Folder
                        } else {
                            IconName::File
                        })
                        .size(icon::XS)
                        .text_color(p.text_subtle),
                    )
                    .child(name),
            );
        }
        let mut list = div().flex().flex_col().gap(space::S1);
        for e in learn::exercises(opts) {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .text_ui()
                    .child(
                        div()
                            .w(size::ICON_BUTTON_SM)
                            .flex_none()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(format!("{}", e.number)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(e.title))
                    .child(
                        div()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(e.guide.label),
                    ),
            );
        }
        section("Preview", cx)
            .child(cmds)
            .child(ui::section_label("Exercises", cx))
            .child(list)
            .child(ui::badge(format!("{} files", paths.len()), None, cx))
            .child(files)
            .into_any_element()
    }

    /// Create for the Learn template: writes the files on a worker.
    pub(super) fn create_learn(&mut self, cx: &mut Context<Self>) {
        let spec = self.spec(cx);
        let opts = self.learn_options();
        let (location, folder, app, module) = (
            spec.location.clone(),
            spec.folder(),
            spec.app.clone(),
            spec.module_name(),
        );
        self.log.clear();
        self.run = Run::Busy {
            title: format!("Creating {folder}").into(),
            command: "Writing the Learn Elixir project".into(),
            step: None,
            started: Instant::now(),
            cancel: ide_mix::new_project::Cancel::new(),
            cancelling: false,
        };
        cx.notify();
        let t0 = Instant::now();
        cx.spawn(async move |this, cx| {
            let first = learn::first_file(&app);
            let r = cx
                .background_executor()
                .spawn(async move { learn::write(&location, &folder, &app, &module, opts) })
                .await;
            this.update(cx, |this, cx| {
                match r {
                    Ok(root) => {
                        log::info!(
                            "new_project: learn project at {} in {:.1} ms",
                            root.display(),
                            t0.elapsed().as_secs_f64() * 1000.0
                        );
                        this.run = Run::Idle;
                        let open: Vec<PathBuf> = vec![root.join("README.md"), root.join(first)];
                        cx.emit(NewProjectEvent::Created {
                            summary: format!("Created {}", root.display()).into(),
                            fetch: opts.phoenix,
                            open,
                            root,
                        });
                    }
                    Err(e) => {
                        this.run = Run::Failed {
                            title: "Could not create the project".into(),
                            error: format!("{e}. Nothing was left in the location.").into(),
                        };
                    }
                }
                this.check_target(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn tree_box(cx: &App) -> Div {
    let p = *design::colors(cx);
    div()
        .flex()
        .flex_col()
        .font_family(
            gpui_kit::component::ActiveTheme::theme(cx)
                .mono_font_family
                .clone(),
        )
        .text_small()
        .p(space::S2)
        .rounded(radius::MD)
        .bg(p.inset)
        .border_1()
        .border_color(p.border)
}
