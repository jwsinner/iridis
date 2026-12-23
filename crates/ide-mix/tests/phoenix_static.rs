//! C-23: the static Phoenix and Ecto facts on the phoenix fixture (and the richer overlay in
//! `crates/ide-index/tests/framework/overlay`) agree with what Mix printed for them.
//!
//! The `phx_routes_*.txt` files are `mix phx.routes` output captured on Elixir 1.20.5 /
//! Phoenix 1.8.19 (`tests/phoenix_ecto.rs` re-runs Mix and checks again, gated).

use std::path::{Path, PathBuf};

use ide_index::framework::{FrameworkFacts, RouteKind, TagName, heex};
use ide_mix::phoenix::{compare, parse_routes};

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let name = e.file_name();
        if name == "_build" || name == "deps" {
            continue;
        }
        let p = e.path();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&p, &to.join(&name));
        } else {
            std::fs::copy(&p, to.join(&name)).unwrap();
        }
    }
}

/// A copy of fixtures/phoenix, with the overlay on top if `overlay`.
fn project(tag: &str, overlay: bool) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("c23-static-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&manifest().join("../../fixtures/phoenix"), &dir);
    if overlay {
        copy_dir(
            &manifest().join("../ide-index/tests/framework/overlay"),
            &dir,
        );
        // The overlay adds ecto_sql (as the gated test's mix.exs does).
        let lock = std::fs::read_to_string(dir.join("mix.lock")).unwrap();
        std::fs::write(
            dir.join("mix.lock"),
            lock.replacen(
                "%{\n",
                "%{\n  \"ecto_sql\": {:hex, :ecto_sql, \"3.15.0\"},\n",
                1,
            ),
        )
        .unwrap();
    }
    dir
}

fn golden(name: &str) -> String {
    std::fs::read_to_string(manifest().join("../ide-index/tests/framework").join(name)).unwrap()
}

fn statics(f: &FrameworkFacts) -> Vec<&ide_index::framework::Route> {
    let mut v: Vec<_> = f
        .routers()
        .into_iter()
        .flat_map(|(_, r)| r.routes.iter())
        .collect();
    v.extend(f.sockets().into_iter().map(|(_, s)| s));
    v
}

#[test]
fn fixture_routes_match_mix_phx_routes() {
    let dir = project("fixture", false);
    let f = FrameworkFacts::build(&dir, None);
    assert!(f.adapters.phoenix && f.adapters.live_view);
    let mix = parse_routes(&golden("phx_routes_fixture.txt"));
    assert_eq!(mix.len(), 10);
    let s = statics(&f);
    let c = compare(&s, &mix);
    assert!(c.agrees(), "{c:?}\nstatic: {s:#?}");
    assert_eq!(c.matched.len(), 10);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn overlay_routes_match_mix_phx_routes() {
    let dir = project("overlay", true);
    let f = FrameworkFacts::build(&dir, None);
    let mix = parse_routes(&golden("phx_routes_overlay.txt"));
    let s = statics(&f);
    let c = compare(&s, &mix);
    assert!(c.agrees(), "{c:#?}\nstatic: {s:#?}\nmix: {mix:#?}");
    assert_eq!(c.matched.len(), mix.len());
    // The test-only route is known and explained, not a difference.
    assert_eq!(c.not_in_dev.len(), 1);
    assert_eq!(s[c.not_in_dev[0]].path, "/test-only");
    // Order is Phoenix's (definition order, resources actions in Phoenix's order).
    let pairs: Vec<usize> = c.matched.iter().map(|&(_, m)| m).collect();
    let mut sorted = pairs.clone();
    sorted.sort();
    assert_eq!(pairs, sorted, "static order differs from mix phx.routes");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rebuild_reuses_unchanged_files() {
    let dir = project("reuse", true);
    let a = FrameworkFacts::build(&dir, None);
    assert!(a.stats.parsed > 5, "{:?}", a.stats);
    let b = FrameworkFacts::build(&dir, Some(&a));
    assert_eq!(b.stats.read, 0, "{:?}", b.stats);
    assert_eq!(b.stats.reused, a.stats.files);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn components_schemas_and_migrations() {
    let dir = project("facts", true);
    let f = FrameworkFacts::build(&dir, None);
    // CoreComponents' declarations.
    let (_, core) = f.module("ShopWeb.CoreComponents").expect("core components");
    let input = core.components.iter().find(|c| c.name == "input").unwrap();
    assert!(input.attrs.iter().any(|a| a.name == "field" && a.required));
    assert!(input.global().is_some());
    let table = core.components.iter().find(|c| c.name == "table").unwrap();
    let col = table.slots.iter().find(|s| s.name == "col").unwrap();
    assert!(col.required && col.attrs.iter().any(|a| a.name == "label"));
    // `use ShopWeb, :live_view` brings CoreComponents and the Layouts alias.
    let (_, live) = f.module("ShopWeb.ProductLive.Index").unwrap();
    let scope = f.scope_of(live);
    assert!(
        scope.imports.iter().any(|i| i == "ShopWeb.CoreComponents"),
        "{scope:?}"
    );
    let (m, c) = f
        .resolve_component(live, &scope, &TagName::Local("button".into()))
        .unwrap();
    assert_eq!(
        (m.name.as_str(), c.name.as_str()),
        ("ShopWeb.CoreComponents", "button")
    );
    let (m, _) = f
        .resolve_component(
            live,
            &scope,
            &TagName::Remote("Layouts".into(), "app".into()),
        )
        .expect("Layouts.app through the injected alias");
    assert_eq!(m.name, "ShopWeb.Layouts");
    // Templates belong to the module that embeds them.
    let tpl = dir.join("lib/shop_web/controllers/product_html/index.html.heex");
    assert_eq!(f.template_owner(&tpl).unwrap().name, "ShopWeb.ProductHTML");
    // Schemas.
    let (_, p) = f.schema("Shop.Store.Product").unwrap();
    assert_eq!(p.source.as_deref(), Some("products"));
    assert!(p.fields.iter().any(|x| x.name == "sku"));
    assert!(
        p.fields
            .iter()
            .any(|x| x.name == "inserted_at" && x.ty == ":utc_datetime")
    );
    assert_eq!(p.changesets.len(), 2);
    assert_eq!(p.embeds[0].module, "Shop.Store.Dimensions");
    let (_, r) = f.schema("Shop.Store.Review").unwrap();
    assert!(
        r.fields
            .iter()
            .any(|x| x.name == "written_by_id" && x.implied)
    );
    assert_eq!(r.embeds[0].module, "Shop.Store.Review.Photo");
    assert_eq!(r.embeds[0].inline.len(), 2);
    let (_, d) = f.schema("Shop.Store.Dimensions").unwrap();
    assert_eq!(d.source, None);
    let (_, catalog) = f.schema("Shop.Catalog.Product").unwrap();
    assert_eq!(catalog.source, None);
    // Migrations and the tables they touch.
    let ms = f.migrations();
    assert_eq!(ms.len(), 3);
    assert_eq!(ms[0].1.version, 20261201000000);
    assert_eq!(ms[2].1.name, "add_sku_to_products");
    let touching: Vec<u64> = f
        .migrations_for_table("products")
        .iter()
        .map(|(_, m, _)| m.version)
        .collect();
    assert_eq!(touching, [20261201000000, 20261203000000, 20261203000000]);
    // Verified routes.
    let uses = f.uses_of_path("/products/:id");
    assert!(!uses.is_empty());
    let best = f.routes_for_path("/products/#{@id}/reviews");
    assert_eq!(best[0].1.path, "/products/:product_id/reviews");
    assert_eq!(best[0].1.verb, "GET");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn heex_checks_report_phoenix_warnings() {
    let dir = project("heex", true);
    let f = FrameworkFacts::build(&dir, None);
    let (_, live) = f.module("ShopWeb.ProductLive.Index").unwrap();
    let scope = f.scope_of(live);
    let src = r#"<.input label="x" bogus="1" /> <.input field={@f} {@rest} /> <.table id="t" rows={@r}><:col labl="a">x</:col><:nope /></.table> <.header /> <.button class="x" phx-click="go">Go</.button>"#;
    let tags = heex::tags(src.as_bytes(), 0, src.len());
    let mut out = Vec::new();
    heex::check(
        &tags,
        |t| {
            f.resolve_component(live, &scope, t).map(|(m, c)| {
                let mut s = m.name.clone();
                s.push('.');
                s.push_str(&c.name);
                s.push_str("/1");
                (c, s)
            })
        },
        &mut out,
    );
    let msgs: Vec<&str> = out.iter().map(|p| p.message.as_str()).collect();
    assert!(
        msgs.contains(
            &"missing required attribute \"field\" for component ShopWeb.CoreComponents.input/1"
        ),
        "{msgs:#?}"
    );
    assert!(
        msgs.contains(
            &"undefined attribute \"bogus\" for component ShopWeb.CoreComponents.input/1"
        ),
        "{msgs:#?}"
    );
    assert!(msgs.contains(&"undefined attribute \"labl\" in slot \"col\" for component ShopWeb.CoreComponents.table/1"), "{msgs:#?}");
    assert!(
        msgs.contains(&"undefined slot \"nope\" for component ShopWeb.CoreComponents.table/1"),
        "{msgs:#?}"
    );
    assert!(
        msgs.contains(
            &"missing required slot \"inner_block\" for component ShopWeb.CoreComponents.header/1"
        ),
        "{msgs:#?}"
    );
    // The spread call, the button with globals and slot content: nothing more.
    assert_eq!(out.len(), 5, "{msgs:#?}");
    // Routes are not touched by the fixture's code: only the overlay's macro-free router.
    assert!(
        f.routers()[0]
            .1
            .routes
            .iter()
            .all(|r| r.kind != RouteKind::Macro)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
