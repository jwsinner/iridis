//! O-01 acceptance in an instrumented run: the helper's Logger handler (ADR 0797) gives the
//! entries their structure, and the text recogniser alone gives the same entries for the
//! same console text. A real `mix phx.server` of a copy of `fixtures/phoenix` with a small
//! overlay (a GenServer with a large, secret-holding state that crashes, a route that
//! raises, `request_id` metadata and SASL reports).
//!
//! Ignored by default (no BEAM toolchain in plain test runs). Run with one cell's `elixir`
//! and `erl` first on `PATH`:
//!
//! ```sh
//! PATH=~/.local/iridis-toolchains/elixir-1.20.5-otp-29/bin:~/.local/iridis-toolchains/otp-29.2/bin:$PATH \
//!   IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-output --test log_elixir -- --ignored --nocapture
//! ```
//!
//! The fixture's dependencies come from the local Hex cache (`HEX_OFFLINE=1`, never hex.pm).

#![allow(missing_docs)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ide_mix::toolchain::{LoginShell, MethodConfig, Request, Trust, resolve};
use ide_mix::{ToolKind, TrustStore};
use ide_output::display;
use ide_output::frames::Classifier;
use ide_output::handler::Record;
use ide_output::rows::{Expansion, Filter, Rows};
use ide_output::{Kind, Output, Source};
use ide_proc::{StdioMode, StopOptions, Supervisor};
use ide_runtime::helper::log::LogRecord;
use ide_runtime::helper::{HelperDist, RunOptions, RunState, RuntimeRun};

const T: Duration = Duration::from_secs(120);

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with Elixir on PATH");
    }
    on
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if name == "_build" || name == "deps" {
            continue;
        }
        let dst = to.join(&name);
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

const ROUTER: &str = r#"defmodule ShopWeb.Router do
  use ShopWeb, :router

  pipeline :api do
    plug :accepts, ["json"]
  end

  scope "/api", ShopWeb do
    pipe_through :api
    get "/products", ProductController, :index
    get "/cart", CartController, :show
    get "/cart/crash/:kind", CartController, :crash
    get "/boom", BoomController, :boom
  end
end

defmodule ShopWeb.BoomController do
  use ShopWeb, :controller

  def boom(_conn, %{"api_key" => _key}), do: raise(ArgumentError, "no such coupon")
end
"#;

const APPLICATION: &str = r#"defmodule Shop.Application do
  @moduledoc false
  use Application

  @impl true
  def start(_type, _args) do
    children = [
      {Phoenix.PubSub, name: Shop.PubSub},
      Shop.Catalog,
      Shop.Cart,
      ShopWeb.Endpoint
    ]

    Supervisor.start_link(children, strategy: :one_for_one, name: Shop.Supervisor)
  end

  @impl true
  def config_change(changed, _new, removed) do
    ShopWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end
"#;

/// A compiled copy of the fixture with the overlay, without the asset watchers.
fn shop(sup: &Supervisor, tc: &ide_mix::Toolchain) -> PathBuf {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("o01-shop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&repo().join("fixtures/phoenix"), &dir);
    let overlay = repo().join("crates/ide-output/tests/corpus/overlay/base");
    std::fs::copy(
        overlay.join("lib/shop/cart.ex"),
        dir.join("lib/shop/cart.ex"),
    )
    .unwrap();
    std::fs::write(dir.join("lib/shop/application.ex"), APPLICATION).unwrap();
    std::fs::write(dir.join("lib/shop_web/router.ex"), ROUTER).unwrap();
    // The CartController of the corpus overlay (the other controllers need Ecto).
    let ctl = std::fs::read_to_string(overlay.join("lib/shop_web/controllers/o01_controllers.ex"))
        .unwrap();
    let start = ctl.find("defmodule ShopWeb.CartController").unwrap();
    let end = start + ctl[start..].find("\nend\n").unwrap() + 5;
    std::fs::write(
        dir.join("lib/shop_web/controllers/cart_controller.ex"),
        &ctl[start..end],
    )
    .unwrap();
    let cfg = dir.join("config/dev.exs");
    let text = std::fs::read_to_string(&cfg).unwrap();
    let s = text.find("  watchers: [").unwrap();
    let e = s + text[s..].find("\n  ],").unwrap() + "\n  ],".len();
    let mut text = format!("{}  watchers: [],{}", &text[..s], &text[e..]);
    text.push_str("\nconfig :logger, handle_sasl_reports: true\n");
    std::fs::write(&cfg, text).unwrap();
    let cc = dir.join("config/config.exs");
    let text = std::fs::read_to_string(&cc).unwrap().replace(
        "config :logger, :default_formatter, format: \"$time $metadata[$level] $message\\n\"",
        "config :logger, :default_formatter, format: \"$time $metadata[$level] $message\\n\", metadata: [:request_id]",
    );
    std::fs::write(&cc, text).unwrap();
    for args in [&["deps.get"][..], &["compile"][..]] {
        let spec = tc
            .command(ToolKind::Mix)
            .unwrap()
            .args(args.iter().copied())
            .cwd(&dir)
            .env("MIX_ENV", "dev")
            .env("HEX_OFFLINE", "1");
        let mut p = sup.spawn(&spec).unwrap();
        let mut out = String::new();
        if let Some(mut s) = p.take_stdout() {
            let _ = s.read_to_string(&mut out);
        }
        if let Some(mut s) = p.take_stderr() {
            let _ = s.read_to_string(&mut out);
        }
        assert_eq!(
            p.wait().unwrap(),
            ide_proc::ExitInfo::Code(0),
            "mix {args:?}: {out}"
        );
    }
    dir
}

fn get(port: u16, path: &str) -> u16 {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else {
        return 0;
    };
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let _ = write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    let mut b = Vec::new();
    let _ = s.read_to_end(&mut b);
    let head = String::from_utf8_lossy(&b);
    head.split(' ')
        .nth(1)
        .and_then(|x| x.parse().ok())
        .unwrap_or(0)
}

/// What the run printed, and the handler's records.
fn capture() -> (Vec<u8>, Vec<LogRecord>) {
    let sup = Supervisor::new();
    let mut req = Request::new(None, Trust::NoProject);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    eprintln!(
        "cell: Elixir {} / OTP {}",
        tc.versions.elixir.as_ref().unwrap(),
        tc.versions.otp.as_ref().unwrap().full
    );
    let dir = shop(&sup, &tc);
    let dist =
        HelperDist::install(&Path::new(env!("CARGO_TARGET_TMPDIR")).join("o01-helper")).unwrap();
    let project = TrustStore::in_memory().trust(&dir, None).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let spec = tc
        .command(ToolKind::Mix)
        .unwrap()
        .args(["phx.server", "--no-compile"])
        .env("MIX_ENV", "dev")
        .env("PORT", port.to_string())
        .stdout(StdioMode::Piped)
        .stderr(StdioMode::Piped);
    let mut run = RuntimeRun::start(
        &sup,
        &project,
        &dir,
        spec,
        &dist,
        RunOptions {
            attach_timeout: T,
            ..RunOptions::default()
        },
    )
    .unwrap();
    // Both pipes into one buffer, in arrival order (as the console's reader threads do).
    let text = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut readers = Vec::new();
    let outs: [Option<Box<dyn Read + Send>>; 2] = [
        run.process_mut()
            .take_stdout()
            .map(|r| Box::new(r) as Box<dyn Read + Send>),
        run.process_mut()
            .take_stderr()
            .map(|r| Box::new(r) as Box<dyn Read + Send>),
    ];
    for mut r in outs.into_iter().flatten() {
        let t = text.clone();
        readers.push(std::thread::spawn(move || {
            let mut b = [0u8; 8192];
            while let Ok(n) = r.read(&mut b) {
                if n == 0 {
                    break;
                }
                t.lock().unwrap().extend_from_slice(&b[..n]);
            }
        }));
    }
    if *run.state() == RunState::Starting {
        assert_eq!(
            *run.wait_attached(T),
            RunState::Attached,
            "helper did not attach"
        );
    }
    let client = run.client().expect("attached");
    assert!(
        client.log_start().unwrap().wait().unwrap(),
        "handler installed"
    );
    let deadline = Instant::now() + T;
    while get(port, "/api/products") != 200 {
        assert!(Instant::now() < deadline, "the endpoint did not answer");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(get(port, "/api/boom?api_key=O01CANARY-param-5d1e"), 500);
    get(port, "/api/cart/crash/coupon");
    std::thread::sleep(Duration::from_millis(500));
    get(port, "/api/cart");
    std::thread::sleep(Duration::from_millis(1500));
    let mut records = Vec::new();
    let mut after = 0;
    loop {
        let page = client
            .log_read(after, 512, Duration::from_millis(300))
            .unwrap()
            .wait()
            .unwrap();
        if page.records.is_empty() {
            break;
        }
        after = page.next;
        records.extend(page.records);
    }
    let _ = client.log_stop().map(|p| p.wait());
    let _ = run.stop(StopOptions::with_grace(Duration::from_secs(3)));
    for r in readers {
        let _ = r.join();
    }
    let _ = std::fs::remove_dir_all(&dir);
    let bytes = text.lock().unwrap().clone();
    (bytes, records)
}

/// `(kind, lines)` of the top-level entries that are not blank.
fn shape(o: &Output) -> Vec<(Kind, u64, u64)> {
    o.entries()
        .filter(|e| e.parent.is_none() && e.kind != Kind::Blank)
        .map(|e| (e.kind, e.lines.start, e.lines.end))
        .collect()
}

fn no_canary(o: &Output) {
    let mut rows = Rows::default();
    let mut exp = Expansion::default();
    for e in o.entries() {
        exp.open(e);
    }
    rows.update(o, &exp, &Filter::default(), &|_| false);
    for r in rows.rows() {
        let t = display::row_text(o, r);
        assert!(!t.contains("O01CANARY"), "{t}");
    }
    for e in o.entries() {
        assert!(!display::copy_text(o, e).contains("O01CANARY"));
        if let Some(h) = e.handler.as_deref()
            && let Some(state) = h.state.clone()
        {
            let mut v = ide_runtime::helper::inspect::TermView::new(state);
            v.expand_all();
            let mut s = String::new();
            for i in 0..v.rows().len() {
                s.clear();
                v.write_row(i, &mut s);
                assert!(!s.contains("O01CANARY"), "{s}");
            }
        }
    }
}

#[test]
#[ignore = "needs Elixir on PATH and IRIDIS_ELIXIR_TESTS=1"]
fn the_handler_gives_the_structure_and_text_gives_the_same_entries() {
    if !enabled() {
        return;
    }
    let (bytes, records) = capture();
    assert!(!records.is_empty(), "no records");
    let lines = ide_output::clean::lines(&bytes);
    let cls = || Classifier::with_apps(&["shop"]);

    // Text only.
    let mut text = Output::new(cls());
    for l in &lines {
        text.push_line(l);
    }
    text.finish();

    // Records first (an instrumented run whose records arrive before the lines).
    let mut first = Output::new(cls());
    for r in records.iter().cloned() {
        first.push_record(Record::from_log(r));
    }
    for l in &lines {
        first.push_line(l);
    }
    first.finish();

    // Records after the lines (the usual order: the console is faster than LOG_READ).
    let mut late = Output::new(cls());
    for l in &lines {
        late.push_line(l);
    }
    for r in records.iter().cloned() {
        late.push_record(Record::from_log(r));
    }
    late.finish();

    eprintln!(
        "{} lines, {} records; text {:?}; first {:?}; late {:?}",
        lines.len(),
        records.len(),
        text.stats(),
        first.stats(),
        late.stats()
    );
    // Same entries from text alone as with the handler.
    assert_eq!(shape(&text), shape(&first), "records first");
    assert_eq!(shape(&text), shape(&late), "records late");
    for o in [&text, &first, &late] {
        let crash = o
            .entries()
            .find(|e| e.kind == Kind::Crash)
            .expect("a crash card");
        assert!(display::headline(o, crash).contains("Shop.Cart"));
        assert!(
            o.entries()
                .any(|e| e.request.as_ref().is_some_and(|r| r.status == Some(500))),
            "a 500 request"
        );
        no_canary(o);
    }
    // Structure from the handler: sources, levels and the crash's state as a term.
    for o in [&first, &late] {
        let handled = o.entries().filter(|e| e.source == Source::Handler).count();
        assert!(handled >= 3, "{handled} entries from the handler");
        let crash = o.entries().find(|e| e.kind == Kind::Crash).unwrap();
        assert_eq!(crash.source, Source::Handler);
        let h = crash.handler.as_deref().expect("handler facts");
        assert!(h.state.is_some(), "the state from the handler");
        assert_eq!(o.stats().records_mismatched, 0);
    }
}
