//! Help → Export Diagnostics (F-05a; ADR 0631): what the workspace knows goes into the
//! bundle's inputs on the UI thread (in memory, cheap); the doctor report, the trace export,
//! the file reads and the redaction run on a background thread (`DiagnosticsView::new`).

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use ide_diag::Inputs;

use super::{Aux, Workspace};
use crate::diagnostics_ui::{DiagnosticsEvent, DiagnosticsView};

/// The commit the build came from (`build.rs`): a short hash in release builds, "dev" in
/// debug builds (asking git on every debug build would cost a process per compile).
pub(crate) const COMMIT: &str = env!("IRIDIS_COMMIT");

impl Workspace {
    /// Opens the export preview in the editor area and starts collecting.
    pub(super) fn export_diagnostics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Aux::Diagnostics { view, .. }) = &self.aux {
            let focus = view.focus_handle(cx);
            window.focus(&focus, cx);
            return;
        }
        let inputs = self.diagnostics_inputs(window, cx);
        let tc = self.services.read(cx).current_toolchain();
        let root = self.root.clone();
        let view =
            cx.new(|cx| DiagnosticsView::new(inputs, move |inputs| fill(inputs, tc, root), cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &DiagnosticsEvent, window, cx| match ev {
                DiagnosticsEvent::Close => this.close_aux(window, cx),
            },
        );
        let focus = view.focus_handle(cx);
        self.aux = Some(Aux::Diagnostics { view, _sub: sub });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// What the UI thread contributes: About's lines plus the build, window and GPU.
    fn diagnostics_inputs(&self, window: &Window, cx: &App) -> Inputs {
        let mut about: Vec<(String, String)> = self
            .about_lines(cx)
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        // After Version (About's first line): the commit and the target triple.
        let at = usize::from(!about.is_empty());
        about.insert(at, ("Commit".into(), COMMIT.into()));
        about.insert(
            at + 1,
            (
                "Target".into(),
                format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
            ),
        );
        let size = window.viewport_size();
        about.push((
            "Window".into(),
            format!(
                "{:.0} × {:.0} pt at {}× scale",
                f32::from(size.width),
                f32::from(size.height),
                window.scale_factor()
            ),
        ));
        about.push((
            "Theme".into(),
            format!(
                "{:?} (preference {:?})",
                cx.theme().mode,
                crate::design::theme_pref(cx)
            ),
        ));
        match window.gpu_specs() {
            Some(g) => {
                about.push(("GPU".into(), g.device_name.clone()));
                about.push((
                    "GPU driver".into(),
                    format!("{} {}", g.driver_name, g.driver_info)
                        .trim()
                        .to_owned(),
                ));
                if g.is_software_emulated {
                    about.push((
                        "GPU note".into(),
                        "software rendering (no hardware GPU in use)".into(),
                    ));
                }
            }
            None => about.push(("GPU".into(), "not reported by this platform".into())),
        }
        about.push((
            "Uptime".into(),
            format!("{:.0} s", crate::perf::get_elapsed_ms() / 1000.),
        ));

        let data = crate::paths::data_dir();
        let mut logs = Vec::new();
        let mut settings = Vec::new();
        if let Some(d) = &data {
            let l = d.join("logs");
            logs.push((
                "logs/iridis.log".into(),
                l.join("iridis.log"),
                "this session's log (release builds)".into(),
            ));
            logs.push((
                "logs/iridis.previous.log".into(),
                l.join("iridis.previous.log"),
                "the previous session's log".into(),
            ));
            settings.push((
                crate::settings::FILE.into(),
                d.join(crate::settings::FILE),
                "your settings file".into(),
            ));
            settings.push((
                crate::keymap::FILE.into(),
                d.join(crate::keymap::FILE),
                "your key bindings".into(),
            ));
        }
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        Inputs {
            about,
            logs,
            recent_log: crate::logging::recent(),
            settings,
            projects: self.root.iter().cloned().collect(),
            now_unix,
            ..Inputs::default()
        }
    }
}

/// The background half: the toolchain doctor's report and the perf trace.
fn fill(
    inputs: &mut Inputs,
    tc: Option<Arc<ide_mix::toolchain::Toolchain>>,
    root: Option<PathBuf>,
) {
    use ide_toolchain::doctor;
    use ide_toolchain::{Layout, Requested, platform};
    inputs.toolchain = Some(match tc {
        Some(tc) => {
            let env = ide_mix::HostEnv::current();
            let layout = Layout::from_env(&env);
            let installs = layout.as_ref().map(Layout::discover).unwrap_or_default();
            let requested = Requested::discover(root.as_deref(), &env);
            let platform = platform::current();
            let report = doctor::report(&doctor::Input {
                toolchain: &tc,
                installs: &installs,
                layout: layout.as_ref(),
                requested: &requested,
                platform: &platform,
            });
            doctor::text(&report, &tc)
        }
        None => "No toolchain resolved yet (open a Mix project, then export again).\n".into(),
    });
    let mut trace = Vec::new();
    if let Ok(true) = ide_perf::trace::write_json(&mut trace) {
        inputs.trace_json = Some(trace);
    }
}
