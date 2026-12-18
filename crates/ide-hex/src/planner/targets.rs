//! Which `mix.exs` receives a dependency (W12 step 4): the project, or in an umbrella the
//! root (tooling) or a child app, from the application model (provisional or probed,
//! ADR 0132/0133). And the Mix command the preview shows (W12 step 6).

use std::path::{Path, PathBuf};

use ide_mix::ProjectModel;

use super::plan::AddRequest;

/// What kind of `mix.exs` a target is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    /// A single-app project.
    Project,
    /// An umbrella root: its deps are for the root's own tasks (tooling); children don't
    /// see them at runtime.
    UmbrellaRoot,
    /// An umbrella child app.
    UmbrellaChild,
}

/// One `mix.exs` the user can choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// Kind.
    pub kind: TargetKind,
    /// The app name (`None` for an umbrella root).
    pub app: Option<String>,
    /// The `mix.exs` path.
    pub mix_exs: PathBuf,
    /// A hint for the chooser ("tooling only").
    pub note: Option<&'static str>,
}

/// The targets of `model`: the project; or the umbrella root then each child, by name.
pub fn targets(model: &ProjectModel) -> Vec<Target> {
    if !model.umbrella {
        return vec![Target {
            kind: TargetKind::Project,
            app: model.apps.first().map(|a| a.name.clone()),
            mix_exs: model.root.join("mix.exs"),
            note: None,
        }];
    }
    let mut out = vec![Target {
        kind: TargetKind::UmbrellaRoot,
        app: None,
        mix_exs: model.root.join("mix.exs"),
        note: Some("umbrella root: tooling only (apps don't see these deps at runtime)"),
    }];
    out.extend(model.apps.iter().map(|a| Target {
        kind: TargetKind::UmbrellaChild,
        app: Some(a.name.clone()),
        mix_exs: a.dir.join("mix.exs"),
        note: None,
    }));
    out
}

/// The target to preselect, or `None` when the user must choose: the project; the app
/// containing `current_file`; the only child; the root for tooling (`runtime: false`).
pub fn default_target(
    model: &ProjectModel,
    targets: &[Target],
    current_file: Option<&Path>,
    req: &AddRequest,
) -> Option<usize> {
    if !model.umbrella {
        return (!targets.is_empty()).then_some(0);
    }
    if let Some(app) = current_file.and_then(|f| model.app_for(f)) {
        let hit = targets.iter().position(|t| {
            t.kind == TargetKind::UmbrellaChild && t.app.as_deref() == Some(&app.name)
        });
        if hit.is_some() {
            return hit;
        }
    }
    if !req.runtime {
        return targets
            .iter()
            .position(|t| t.kind == TargetKind::UmbrellaRoot);
    }
    let children: Vec<usize> = (0..targets.len())
        .filter(|i| targets[*i].kind == TargetKind::UmbrellaChild)
        .collect();
    match children.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// The Mix command a dependency add runs (shown in the preview; run by C-13 through the
/// job queue in a trusted project).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixCommand {
    /// Arguments after the `mix` executable.
    pub args: Vec<String>,
    /// Working directory: the Mix root (umbrella children share the root's deps and lock).
    pub cwd: PathBuf,
}

impl MixCommand {
    /// `mix deps.get` as the preview shows it.
    pub fn display(&self) -> String {
        let mut s = String::from("mix");
        for a in &self.args {
            s.push(' ');
            s.push_str(a);
        }
        s
    }
}

/// `mix deps.get` in the project root.
pub fn mix_command(model: &ProjectModel) -> MixCommand {
    MixCommand {
        args: vec!["deps.get".to_owned()],
        cwd: model.root.clone(),
    }
}

/// `mix deps.unlock --unused` in the project root: after a removal (C-15) it drops the
/// lock entries no declared dependency needs any more, and leaves `deps/` alone.
pub fn unlock_command(model: &ProjectModel) -> MixCommand {
    MixCommand {
        args: vec!["deps.unlock".to_owned(), "--unused".to_owned()],
        cwd: model.root.clone(),
    }
}

/// `mix deps.clean <app>` in the project root: deletes `deps/<app>` and its build output
/// (C-15, only when the user ticks "also delete"). `app` must be an app name (the caller
/// has it from a parsed declaration).
pub fn clean_command(model: &ProjectModel, app: &str) -> MixCommand {
    MixCommand {
        args: vec!["deps.clean".to_owned(), app.to_owned()],
        cwd: model.root.clone(),
    }
}
