//! The first-run sheet's "New to Elixir?" section (N-01; ADR 0701): where to start, and
//! the three tools that show what Elixir code does (the macro viewer, Evaluate Selection,
//! the runtime view). One row each, with the keys bound now (or the palette command).

use gpui_kit::component::Icon;
use gpui_kit::{Action, App, Div, FontWeight, ParentElement as _, SharedString, Styled as _, div};

use crate::actions::{EvaluateSelection, NewProject, ShowRuntime, ToggleMacroViewer};
use crate::design::{self, TypeScale as _, icon, radius, space};

type Lucide = gpui_kit::assets::IconName;

struct Item {
    icon: Lucide,
    title: &'static str,
    body: &'static str,
    action: fn() -> Box<dyn Action>,
    /// The palette command, shown when the action has no keys.
    command: &'static str,
}

const ITEMS: &[Item] = &[
    Item {
        icon: Lucide::GraduationCap,
        title: "Learn Elixir in Iridis",
        body: "New Project → Learn Elixir: eight small exercises as failing tests. Make each one pass.",
        action: || Box::new(NewProject),
        command: "New Project…",
    },
    Item {
        icon: Lucide::Layers,
        title: "See what a macro writes",
        body: "Put the cursor on a use line, a defstruct or any macro call, then open the macro viewer.",
        action: || Box::new(ToggleMacroViewer),
        command: "Toggle Macro Viewer",
    },
    Item {
        icon: Lucide::Play,
        title: "Try a line in IEx",
        body: "Select an expression and evaluate it in the running app or an IEx session; the result shows inline.",
        action: || Box::new(EvaluateSelection),
        command: "Evaluate Selection",
    },
    Item {
        icon: Lucide::Activity,
        title: "Watch processes run",
        body: "The runtime view shows the running app's supervision tree and each process's state.",
        action: || Box::new(ShowRuntime),
        command: "Show Runtime",
    },
];

/// The section's rows with their keys, read once when the sheet opens.
pub(crate) struct Learning {
    keys: Vec<Vec<SharedString>>,
}

impl Learning {
    /// Reads the keys bound now.
    pub(crate) fn read(cx: &App) -> Self {
        Self {
            keys: ITEMS
                .iter()
                .map(|i| crate::whats_new::keys_for(&*(i.action)(), cx))
                .collect(),
        }
    }

    /// The section.
    pub(crate) fn render(&self, cx: &App) -> Div {
        let p = *design::colors(cx);
        let rows =
            div()
                .grid()
                .grid_cols(2)
                .gap(space::S3)
                .children(ITEMS.iter().zip(&self.keys).map(|(i, keys)| {
                    let how: SharedString = match keys.first() {
                        Some(k) => k.clone(),
                        None => format!("Palette: {}", i.command).into(),
                    };
                    div()
                        .flex()
                        .items_start()
                        .gap(space::S2)
                        .p(space::S2)
                        .rounded(radius::MD)
                        .child(
                            div()
                                .size(design::size::ICON_BUTTON)
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(radius::SM)
                                .bg(p.chip)
                                .text_color(p.accent)
                                .child(Icon::new(i.icon).size(icon::MD)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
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
                                                .text_color(p.text)
                                                .child(i.title),
                                        )
                                        .child(design::ui::kbd(how, cx)),
                                )
                                .child(div().text_small().text_color(p.text_muted).child(i.body)),
                        )
                }));
        div()
            .flex()
            .flex_col()
            .gap(space::S2)
            .child(design::ui::section_label("New to Elixir?", cx))
            .child(rows)
    }
}
