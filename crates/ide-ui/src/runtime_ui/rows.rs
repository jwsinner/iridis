//! Display rows and text for the runtime workspace: the supervision tree flattened into the
//! rows a virtualized list draws (built off the UI thread with each tree update), and the
//! formatting of PIDs, functions, sizes and durations (Elixir notation).

use std::time::Duration;

use ide_runtime::helper::model::{
    ChildState, Expansion, NodeKind, PidKey, SupervisionTree, SymMfa, TreeNodeId,
};

/// One row of the tree list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeRow {
    /// A node.
    Node { id: TreeNodeId, depth: u16 },
    /// An expanded supervisor whose children are being fetched.
    Loading { parent: TreeNodeId, depth: u16 },
    /// "… N more" after the first 500 children.
    More {
        parent: TreeNodeId,
        omitted: u64,
        depth: u16,
    },
    /// The scale guard refused the expansion: "N children, confirm to list".
    Refused {
        parent: TreeNodeId,
        count: u64,
        limit: u64,
        depth: u16,
    },
    /// The expansion failed (the message is on the parent's `Expansion::Failed`).
    Failed { parent: TreeNodeId, depth: u16 },
}

impl TreeRow {
    /// Indentation level.
    pub fn depth(&self) -> u16 {
        match *self {
            TreeRow::Node { depth, .. }
            | TreeRow::Loading { depth, .. }
            | TreeRow::More { depth, .. }
            | TreeRow::Refused { depth, .. }
            | TreeRow::Failed { depth, .. } => depth,
        }
    }
}

/// Rows of `tree` in display order: applications, then (for expanded supervisors) their
/// children and the expansion's marker row. Reuses `out`.
pub fn flatten(tree: &SupervisionTree, out: &mut Vec<TreeRow>) {
    enum Item {
        Visit(TreeNodeId, u16),
        Emit(TreeRow),
    }
    out.clear();
    let mut stack: Vec<Item> = Vec::with_capacity(64);
    for r in tree.roots().iter().rev() {
        stack.push(Item::Visit(*r, 0));
    }
    while let Some(item) = stack.pop() {
        let (id, depth) = match item {
            Item::Emit(row) => {
                out.push(row);
                continue;
            }
            Item::Visit(id, depth) => (id, depth),
        };
        let Some(n) = tree.get(id) else { continue };
        out.push(TreeRow::Node { id, depth });
        let open = match n.kind {
            // An application shows its top supervisor (its only child) directly.
            NodeKind::Application => true,
            _ => n.is_supervisor && n.expanded,
        };
        if !open {
            continue;
        }
        let d = depth + 1;
        if n.kind != NodeKind::Application {
            let marker = match &n.expansion {
                Expansion::Pending => Some(TreeRow::Loading {
                    parent: id,
                    depth: d,
                }),
                Expansion::Refused { count, limit } => Some(TreeRow::Refused {
                    parent: id,
                    count: *count,
                    limit: *limit,
                    depth: d,
                }),
                Expansion::Failed(_) => Some(TreeRow::Failed {
                    parent: id,
                    depth: d,
                }),
                Expansion::Listed if n.omitted > 0 => Some(TreeRow::More {
                    parent: id,
                    omitted: n.omitted,
                    depth: d,
                }),
                Expansion::Listed => None,
            };
            // Pushed before the children, so it comes out after them.
            if let Some(m) = marker {
                stack.push(Item::Emit(m));
            }
        }
        for c in tree.children(id).iter().rev() {
            stack.push(Item::Visit(*c, d));
        }
    }
}

/// Elixir notation of a module atom: `Elixir.Foo.Bar` → `Foo.Bar`, `gen_server` →
/// `:gen_server`.
pub fn module_text(m: &str, out: &mut String) {
    match m.strip_prefix("Elixir.") {
        Some(rest) => out.push_str(rest),
        None => {
            out.push(':');
            out.push_str(m);
        }
    }
}

/// `Foo.bar/2` / `:gen_server.loop/7`.
pub fn mfa_text(module: &str, function: &str, arity: u8, out: &mut String) {
    module_text(module, out);
    out.push('.');
    out.push_str(function);
    out.push('/');
    push_u64(out, arity as u64);
}

/// [`mfa_text`] for an interned MFA.
pub fn sym_mfa_text<'a>(
    m: &SymMfa,
    sym: impl Fn(ide_runtime::helper::model::Sym) -> &'a str,
    out: &mut String,
) {
    mfa_text(sym(m.module), sym(m.function), m.arity, out);
}

/// `<0.123.0>`.
pub fn pid_text(p: PidKey) -> String {
    let mut s = String::with_capacity(14);
    p.write(&mut s);
    s
}

/// Appends `n` in decimal.
pub fn push_u64(out: &mut String, n: u64) {
    let mut b = [0u8; 20];
    let mut i = b.len();
    let mut n = n;
    loop {
        i -= 1;
        b[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.push_str(std::str::from_utf8(&b[i..]).unwrap_or("0"));
}

/// `12,345` (thousands separated, as the spec's "2,000 of N").
pub fn grouped(n: u64) -> String {
    let mut digits = String::new();
    push_u64(&mut digits, n);
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `512 B`, `23.4 KB`, `1.2 MB`, `3.0 GB` (decimal units, like the VM's own tools).
pub fn bytes_text(n: u64) -> String {
    if n < 1_000 {
        let mut s = String::new();
        push_u64(&mut s, n);
        s.push_str(" B");
        return s;
    }
    let (v, unit) = if n < 1_000_000 {
        (n as f64 / 1e3, "KB")
    } else if n < 1_000_000_000 {
        (n as f64 / 1e6, "MB")
    } else {
        (n as f64 / 1e9, "GB")
    };
    format!("{v:.1} {unit}")
}

/// `12s`, `4m 05s`, `1h 02m`, `3d 04h`.
pub fn uptime_text(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else if s < 86_400 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else {
        format!("{}d {:02}h", s / 86_400, (s % 86_400) / 3600)
    }
}

/// The state column of a tree node.
pub fn state_text(s: ChildState) -> &'static str {
    match s {
        ChildState::Running => "running",
        ChildState::Restarting => "restarting",
        ChildState::NotRunning => "not running",
        ChildState::Exited => "exited",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ide_runtime::helper::term::EtfWriter;
    use ide_runtime::helper::{Application, Applications, Children, ChildrenUpdate, OwnedPid};

    pub(crate) fn apps() -> Applications {
        let pid = |id| OwnedPid {
            node: "nonode@nohost".into(),
            id,
            serial: 0,
            creation: 1,
        };
        Applications {
            apps: vec![
                Application {
                    name: "otp_lab".into(),
                    description: String::new(),
                    vsn: "0.1.0".into(),
                    top_supervisor: Some(pid(100)),
                    top_name: Some("Elixir.OtpLab.Supervisor".into()),
                },
                Application {
                    name: "stdlib".into(),
                    description: String::new(),
                    vsn: "7.0".into(),
                    top_supervisor: None,
                    top_name: None,
                },
            ],
            omitted: 0,
        }
    }

    /// A CHILDREN answer: `(id, pid, is_supervisor)`, pid 0 = restarting.
    pub(crate) fn children(rows: &[(&str, u32, bool)], omitted: u64) -> ChildrenUpdate {
        let mut w = EtfWriter::new();
        w.map(5).atom("children").list(rows.len() as u32);
        for (id, pid, sup) in rows {
            w.tuple(6);
            w.atom(id);
            if *pid == 0 {
                w.atom("restarting");
            } else {
                w.pid("nonode@nohost", *pid, 0, 1);
            }
            w.atom(if *sup { "supervisor" } else { "worker" });
            w.list(1).atom(id).nil();
            w.atom("undefined")
                .atom(if *sup { "true" } else { "false" });
        }
        if !rows.is_empty() {
            w.nil();
        }
        w.atom("total").int(rows.len() as i64 + omitted as i64);
        w.atom("omitted").int(omitted as i64);
        w.atom("stamp").int(7);
        w.atom("pid").pid("nonode@nohost", 100, 0, 1);
        ChildrenUpdate::Changed(Children::decode(&w.finish()).unwrap())
    }

    #[test]
    fn flatten_shows_apps_supervisors_and_markers() {
        let mut t = SupervisionTree::new();
        t.begin_refresh();
        t.apply_applications(&apps());
        let top = t.top_supervisor("otp_lab").unwrap();
        let mut rows = Vec::new();
        flatten(&t, &mut rows);
        // otp_lab, its top supervisor (collapsed), stdlib (a library application).
        assert_eq!(rows.len(), 3);
        t.expand(top);
        flatten(&t, &mut rows);
        assert!(matches!(rows[2], TreeRow::Loading { depth: 2, .. }));
        t.apply_children(
            top,
            Ok(children(
                &[
                    ("Elixir.OtpLab.Config", 101, false),
                    ("Elixir.OtpLab.WorkerSup", 102, true),
                ],
                3,
            )),
        );
        flatten(&t, &mut rows);
        let depths: Vec<u16> = rows.iter().map(TreeRow::depth).collect();
        assert_eq!(depths, [0, 1, 2, 2, 2, 0]);
        assert!(matches!(rows[4], TreeRow::More { omitted: 3, .. }));
        let TreeRow::Node { id, .. } = rows[3] else {
            panic!("{:?}", rows[3])
        };
        let n = t.get(id).unwrap();
        assert!(n.is_supervisor);
        assert_eq!(n.pid.map(pid_text).as_deref(), Some("<0.102.0>"));
        t.collapse(top);
        flatten(&t, &mut rows);
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn text_formats() {
        let mut s = String::new();
        mfa_text("Elixir.OtpLab.Worker", "init", 1, &mut s);
        s.push(' ');
        mfa_text("gen_server", "loop", 7, &mut s);
        assert_eq!(s, "OtpLab.Worker.init/1 :gen_server.loop/7");
        assert_eq!(grouped(2000), "2,000");
        assert_eq!(grouped(10_104), "10,104");
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1_000_000), "1,000,000");
        assert_eq!(bytes_text(512), "512 B");
        assert_eq!(bytes_text(23_400), "23.4 KB");
        assert_eq!(bytes_text(1_200_000), "1.2 MB");
        assert_eq!(uptime_text(Duration::from_secs(12)), "12s");
        assert_eq!(uptime_text(Duration::from_secs(245)), "4m 05s");
        assert_eq!(uptime_text(Duration::from_secs(3720)), "1h 02m");
        assert_eq!(state_text(ChildState::Restarting), "restarting");
    }
}
