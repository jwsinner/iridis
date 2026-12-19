//! The instructions generators print after writing (ADR 0515), as data: "Add the live
//! routes to your browser scope in lib/shop_web/router.ex:" with the routes, "Remember to
//! update your repository by running migrations: $ mix ecto.migrate", "Please re-fetch
//! your dependencies", a missing `Mailer` module with the code to add.
//!
//! Output is read as paragraphs: prose, optionally followed by an indented block. A block
//! of `$ ` lines is a command; another block is a snippet. A path the paragraph names that
//! exists in the project (or in the change set) becomes an Open action, at the scope the
//! text names when it is the router. Phoenix's route snippets can also be added to the
//! router by the preview itself ([`add_routes`]), shown in the diff like the generator's
//! own edits.

/// Where a route snippet goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteScope {
    /// `scope "/", <App>Web do` with `pipe_through :browser`.
    Browser,
    /// `scope "/api", <App>Web do`.
    Api,
}

/// Something the user can do about a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepAction {
    /// Open a project file (relative path), at a 0-based line when known.
    Open {
        /// The file.
        rel: String,
        /// The line (0-based).
        line: Option<u32>,
    },
    /// Copy the snippet.
    Copy(String),
    /// A `mix` command the generator says to run (arguments after `mix`). `safe`: Iridis
    /// offers to run it (fetching dependencies); others are shown to copy (they change a
    /// database or reach a service).
    Run {
        /// Arguments after `mix`.
        args: Vec<String>,
        /// Offered as a button.
        safe: bool,
    },
    /// Route lines the preview can add to the router ([`add_routes`]).
    Routes {
        /// The router (relative path).
        rel: String,
        /// The routes, dedented.
        snippet: String,
        /// The scope.
        scope: RouteScope,
    },
}

/// One instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostStep {
    /// The prose, joined into one paragraph.
    pub text: String,
    /// The indented block, dedented (commands without `$ `).
    pub snippet: Option<String>,
    /// What can be done.
    pub actions: Vec<StepAction>,
}

/// Tasks offered as a button.
const SAFE: &[&str] = &["deps.get"];

fn is_log_line(l: &str) -> bool {
    let t = l.trim_start();
    t.starts_with("* ")
        || t.starts_with("Compiling ")
        || t.starts_with("Generated ")
        || t.starts_with("==> ")
        || t.starts_with("Resolving Hex")
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// Paths in `text` that look like project files (`lib/…`, `config/…`, `test/…`,
/// `priv/…`, `assets/…`, `mix.exs`), trimmed of punctuation.
fn paths_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in text.split_whitespace() {
        let w =
            w.trim_matches(|c: char| matches!(c, ':' | ',' | '.' | '"' | '\'' | '`' | '(' | ')'));
        let w = w.strip_prefix("./").unwrap_or(w);
        let looks = ["lib/", "config/", "test/", "priv/", "assets/", "apps/"]
            .iter()
            .any(|p| w.starts_with(p))
            || w == "mix.exs";
        if looks && w.contains('.') && !out.iter().any(|o| o == w) {
            out.push(w.to_owned());
        }
    }
    out
}

/// Parses the generator's output. `exists(rel)` says whether a path names a project file
/// (on disk or created by the preview).
pub fn parse_steps(lines: &[String], exists: impl Fn(&str) -> bool) -> Vec<PostStep> {
    let mut steps = Vec::new();
    // Instructions follow the file log (`* creating …`); what comes before it is the
    // generator's own chatter (a question, a warning it then acted on).
    let mut i = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with("* "))
        .map_or(0, |p| p + 1);
    let n = lines.len();
    while i < n {
        let l = lines[i].trim_end();
        if l.trim().is_empty() || is_log_line(l) || indent(l) >= 4 {
            i += 1;
            continue;
        }
        // Prose until a blank line.
        let mut prose = Vec::new();
        while i < n && !lines[i].trim().is_empty() && indent(&lines[i]) < 4 {
            if !is_log_line(&lines[i]) {
                prose.push(lines[i].trim().to_owned());
            }
            i += 1;
        }
        // Blank lines, then an indented block?
        let mut j = i;
        while j < n && lines[j].trim().is_empty() {
            j += 1;
        }
        let mut block = Vec::new();
        if j < n && indent(&lines[j]) >= 4 {
            let mut k = j;
            while k < n && (indent(&lines[k]) >= 4 || lines[k].trim().is_empty()) {
                block.push(lines[k].trim_end().to_owned());
                k += 1;
            }
            while block.last().is_some_and(|b| b.trim().is_empty()) {
                block.pop();
            }
            i = k;
        }
        if prose.is_empty() {
            continue;
        }
        let text = prose.join(" ");
        let min = block
            .iter()
            .filter(|b| !b.trim().is_empty())
            .map(|b| indent(b))
            .min()
            .unwrap_or(0);
        let dedented: Vec<String> = block
            .iter()
            .map(|b| b.get(min..).unwrap_or("").to_owned())
            .collect();
        let commands: Option<Vec<Vec<String>>> = (!dedented.is_empty())
            .then(|| {
                dedented
                    .iter()
                    .filter(|b| !b.trim().is_empty())
                    .map(|b| {
                        b.trim()
                            .strip_prefix("$ ")
                            .map(|c| c.split_whitespace().map(str::to_owned).collect())
                    })
                    .collect()
            })
            .flatten();
        let mut actions = Vec::new();
        let snippet = if let Some(cmds) = &commands {
            for c in cmds {
                if c.first().map(String::as_str) == Some("mix") && c.len() > 1 {
                    let args: Vec<String> = c[1..].to_vec();
                    let safe = SAFE.contains(&args[0].as_str()) && args.len() == 1;
                    actions.push(StepAction::Run { args, safe });
                }
            }
            Some(
                cmds.iter()
                    .map(|c| c.join(" "))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        } else if dedented.is_empty() {
            None
        } else {
            Some(dedented.join("\n"))
        };
        for rel in paths_in(&text) {
            if !exists(&rel) {
                continue;
            }
            let routes = rel.ends_with("router.ex")
                && snippet.as_ref().is_some_and(|s| {
                    s.lines().all(|l| {
                        let t = l.trim_start();
                        t.is_empty()
                            || t.starts_with("live ")
                            || t.starts_with("resources ")
                            || t.starts_with("get ")
                            || t.starts_with("post ")
                    })
                });
            if routes {
                let scope = if text.contains("\"/api\"") || text.contains("api scope") {
                    RouteScope::Api
                } else {
                    RouteScope::Browser
                };
                actions.push(StepAction::Routes {
                    rel: rel.clone(),
                    snippet: snippet.clone().unwrap_or_default(),
                    scope,
                });
            }
            actions.push(StepAction::Open { rel, line: None });
        }
        if let (Some(s), None) = (&snippet, &commands) {
            actions.push(StepAction::Copy(s.clone()));
        }
        steps.push(PostStep {
            text,
            snippet,
            actions,
        });
    }
    steps
}

/// The 0-based line of the scope a route snippet belongs in: `pipe_through :browser` (or
/// `:api`) inside a `scope`, else the `scope "/"` (`scope "/api"`) line.
pub fn scope_line(router: &str, scope: RouteScope) -> Option<u32> {
    let pipe = match scope {
        RouteScope::Browser => "pipe_through :browser",
        RouteScope::Api => "pipe_through :api",
    };
    let lines: Vec<&str> = router.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        if l.trim() == pipe || l.trim().starts_with(&format!("{pipe} ")) {
            // Inside a scope, not the pipeline definition.
            let in_scope = lines[..i]
                .iter()
                .rev()
                .find(|p| {
                    p.trim_start().starts_with("scope ") || p.trim_start().starts_with("pipeline ")
                })
                .is_some_and(|p| p.trim_start().starts_with("scope "));
            if in_scope {
                return Some(i as u32);
            }
        }
    }
    let head = match scope {
        RouteScope::Browser => "scope \"/\",",
        RouteScope::Api => "scope \"/api\",",
    };
    lines
        .iter()
        .position(|l| l.trim_start().starts_with(head))
        .map(|i| i as u32)
}

/// The router with the route lines added at the end of the scope, indented like its
/// other lines, after a blank line; `None` if the scope is not found or the routes are
/// already there.
pub fn add_routes(router: &str, snippet: &str, scope: RouteScope) -> Option<String> {
    let routes: Vec<&str> = snippet
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if routes.is_empty()
        || routes
            .iter()
            .all(|r| router.lines().any(|l| l.trim() == *r))
    {
        return None;
    }
    let at = scope_line(router, scope)? as usize;
    let lines: Vec<&str> = router.split_inclusive('\n').collect();
    // The scope opens on or above `at`; its `end` is the first line at the scope's indent.
    let open = (0..=at)
        .rev()
        .find(|&i| lines[i].trim_start().starts_with("scope "))?;
    let base = indent(lines[open]);
    let end = (at + 1..lines.len()).find(|&i| {
        let t = lines[i].trim();
        t == "end" && indent(lines[i]) == base
    })?;
    let inner = (open + 1..end)
        .filter(|&i| !lines[i].trim().is_empty())
        .map(|i| indent(lines[i]))
        .min()
        .unwrap_or(base + 2);
    let pad = " ".repeat(inner);
    let nl = if router.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut out = String::with_capacity(router.len() + snippet.len() + 64);
    for l in &lines[..end] {
        out.push_str(l);
    }
    if end > open + 1 && !lines[end - 1].trim().is_empty() {
        out.push_str(nl);
    }
    for r in routes {
        out.push_str(&pad);
        out.push_str(r);
        out.push_str(nl);
    }
    for l in &lines[end..] {
        out.push_str(l);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_owned).collect()
    }

    const LIVE: &str = "* creating lib/shop_web/live/item_live/show.ex
* injecting lib/shop/catalog.ex

Add the live routes to your browser scope in lib/shop_web/router.ex:

    live \"/items\", ItemLive.Index, :index
    live \"/items/new\", ItemLive.Form, :new


Remember to update your repository by running migrations:

    $ mix ecto.migrate

";

    const AUTH: &str = "* injecting lib/shop_web/router.ex - plug
Unable to find the \"Shop.Mailer\" module defined.

A mailer module like the following is expected to be defined
in your application in order to send emails.

    defmodule Shop.Mailer do
      use Swoosh.Mailer, otp_app: :shop
    end

Please re-fetch your dependencies with the following command:

    $ mix deps.get

Once you are ready, visit \"/users/register\"
to create your account.
";

    #[test]
    fn live_routes_and_migrate() {
        let s = parse_steps(&lines(LIVE), |p| p == "lib/shop_web/router.ex");
        assert_eq!(s.len(), 2);
        assert!(s[0].text.starts_with("Add the live routes"));
        assert_eq!(
            s[0].snippet.as_deref(),
            Some(
                "live \"/items\", ItemLive.Index, :index\nlive \"/items/new\", ItemLive.Form, :new"
            )
        );
        assert!(matches!(
            &s[0].actions[0],
            StepAction::Routes { scope: RouteScope::Browser, rel, .. } if rel == "lib/shop_web/router.ex"
        ));
        assert!(s[0].actions.contains(&StepAction::Open {
            rel: "lib/shop_web/router.ex".into(),
            line: None
        }));
        assert_eq!(
            s[1].actions,
            [StepAction::Run {
                args: vec!["ecto.migrate".into()],
                safe: false
            }]
        );
    }

    #[test]
    fn auth_mailer_and_deps() {
        let s = parse_steps(&lines(AUTH), |_| false);
        let texts: Vec<&str> = s.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert!(texts[1].starts_with("A mailer module"));
        assert!(
            s[1].snippet
                .as_deref()
                .unwrap()
                .starts_with("defmodule Shop.Mailer do\n  use")
        );
        assert!(matches!(s[1].actions[0], StepAction::Copy(_)));
        assert_eq!(
            s[2].actions,
            [StepAction::Run {
                args: vec!["deps.get".into()],
                safe: true
            }]
        );
        assert!(s[3].actions.is_empty());
    }

    const ROUTER: &str = "defmodule ShopWeb.Router do
  use ShopWeb, :router

  pipeline :browser do
    plug :accepts, [\"html\"]
  end

  scope \"/\", ShopWeb do
    pipe_through :browser

    get \"/\", PageController, :home
  end

  scope \"/api\", ShopWeb do
    pipe_through :api
  end
end
";

    #[test]
    fn routes_go_at_the_end_of_the_scope() {
        assert_eq!(scope_line(ROUTER, RouteScope::Browser), Some(8));
        assert_eq!(scope_line(ROUTER, RouteScope::Api), Some(14));
        let out = add_routes(
            ROUTER,
            "live \"/items\", ItemLive.Index, :index\n",
            RouteScope::Browser,
        )
        .unwrap();
        assert!(out.contains(
            "    get \"/\", PageController, :home\n\n    live \"/items\", ItemLive.Index, :index\n  end\n\n  scope \"/api\""
        ), "{out}");
        // Already there: nothing to do.
        assert!(
            add_routes(
                &out,
                "live \"/items\", ItemLive.Index, :index",
                RouteScope::Browser
            )
            .is_none()
        );
        let api = add_routes(
            ROUTER,
            "resources \"/items\", ItemController",
            RouteScope::Api,
        )
        .unwrap();
        assert!(
            api.contains(
                "    pipe_through :api\n\n    resources \"/items\", ItemController\n  end\nend\n"
            ),
            "{api}"
        );
    }
}
