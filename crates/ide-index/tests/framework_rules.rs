//! C-23 framework rules on small sources (ADRs 0892–0897): router forms, component
//! declarations (including `Phoenix.Component`'s own `attr.(…)`), the HEEx lexer's
//! completion contexts, Phoenix's `inner_block` rule, verified-route matching and Ecto
//! schemas. The end-to-end agreement with Mix is in `ide-mix/tests/phoenix_*.rs`.

use std::path::{Path, PathBuf};

use ide_index::framework::{Context, FrameworkFacts, RouteKind, TagName, heex};

fn facts(files: &[(&str, &str)]) -> FrameworkFacts {
    let root = Path::new("/p");
    let owned: Vec<(PathBuf, &str)> = files.iter().map(|(p, s)| (root.join(p), *s)).collect();
    FrameworkFacts::from_sources(root, &owned)
}

fn routes(f: &FrameworkFacts) -> Vec<(String, String, String, Option<String>)> {
    f.routers()
        .into_iter()
        .flat_map(|(_, r)| r.routes.iter())
        .map(|r| {
            (
                r.verb.clone(),
                r.path.clone(),
                r.module.clone(),
                r.action.clone(),
            )
        })
        .collect()
}

fn row(v: &str, p: &str, m: &str, a: Option<&str>) -> (String, String, String, Option<String>) {
    (v.into(), p.into(), m.into(), a.map(Into::into))
}

#[test]
fn router_scopes_aliases_and_nested_resources() {
    let f = facts(&[(
        "lib/web/router.ex",
        r#"defmodule Web.Router do
  use Phoenix.Router
  scope "/", Web do
    pipe_through :browser
    resources "/posts", PostController, only: [:index, :show] do
      resources "/comments", CommentController, only: [:create]
    end
    resources "/me", AccountController, singleton: true, only: [:show]
    live "/feed", FeedLive, :index
    scope "/admin", Admin, as: :admin do
      get "/", DashController, :home
    end
  end
  forward "/health", Web.Health
end
"#,
    )]);
    assert_eq!(
        routes(&f),
        [
            row("GET", "/posts", "Web.PostController", Some("index")),
            row("GET", "/posts/:id", "Web.PostController", Some("show")),
            row(
                "POST",
                "/posts/:post_id/comments",
                "Web.CommentController",
                Some("create")
            ),
            row("GET", "/me", "Web.AccountController", Some("show")),
            row("GET", "/feed", "Web.FeedLive", Some("index")),
            row("GET", "/admin", "Web.Admin.DashController", Some("home")),
            row("*", "/health", "Web.Health", None),
        ]
    );
    let (_, r) = f.routers()[0];
    assert_eq!(r.routes[0].pipelines, ["browser"]);
    assert_eq!(r.routes[6].kind, RouteKind::Forward);
}

#[test]
fn dev_only_routes_and_library_macros_are_marked() {
    let f = facts(&[(
        "lib/web/router.ex",
        r#"defmodule Web.Router do
  use Phoenix.Router
  if Mix.env() in [:dev, :test] do
    scope "/dev" do
      live_dashboard "/dashboard"
    end
  end
  if Mix.env() == :test do
    get "/only-test", Web.T, :x
  end
end
"#,
    )]);
    let (_, r) = f.routers()[0];
    assert_eq!(r.routes.len(), 2);
    assert_eq!(r.routes[0].kind, RouteKind::Macro);
    assert_eq!(r.routes[0].path, "/dev/dashboard");
    assert!(r.routes[0].unsure.is_some());
    assert_eq!(r.routes[1].in_dev, Some(false));
}

const COMPONENTS: &str = r#"defmodule Web.Core do
  use Phoenix.Component

  attr :kind, :atom, values: [:info, :error], required: true
  attr :rest, :global
  slot :inner_block
  slot :title, required: true do
    attr :class, :string
  end
  def flash(assigns), do: ~H""

  attr = fn name, type, opts -> {name, type, opts} end
  attr.(:href, :string, default: nil)
  slot.(:inner_block, required: true)
  def link(assigns), do: ~H""
end
"#;

#[test]
fn components_take_their_attrs_and_slots_including_anonymous_calls() {
    let f = facts(&[("lib/web/core.ex", COMPONENTS)]);
    let (_, m) = f.module("Web.Core").unwrap();
    let flash = m.components.iter().find(|c| c.name == "flash").unwrap();
    let names: Vec<&str> = flash.attrs.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["kind", "rest"]);
    assert!(flash.attrs[0].required);
    assert_eq!(flash.slots.len(), 2);
    assert_eq!(flash.slots[1].attrs[0].name, "class");
    let link = m.components.iter().find(|c| c.name == "link").unwrap();
    assert_eq!(link.attrs.len(), 1, "attr.(:href, …) is a declaration");
    assert_eq!(link.slots[0].name, "inner_block");
}

fn problems(src: &str) -> Vec<String> {
    let mut page = String::from(
        "defmodule Web.Page do\n  import Web.Core\n  def x(assigns) do\n    ~H\"\"\"\n",
    );
    page.push_str(src);
    page.push_str("\n    \"\"\"\n  end\nend\n");
    let f = facts(&[("lib/web/core.ex", COMPONENTS), ("lib/web/page.ex", &page)]);
    f.check_heex(Path::new("/p/lib/web/page.ex"), &page)
        .into_iter()
        .map(|p| p.message)
        .collect()
}

#[test]
fn heex_checks_follow_phoenix() {
    // A closing tag passes inner_block, even with only slots inside.
    assert_eq!(
        problems(r#"<.link><:x>y</:x></.link>"#),
        ["undefined slot \"x\" for component Web.Core.link/1"]
    );
    assert_eq!(
        problems(r#"<.link />"#),
        ["missing required slot \"inner_block\" for component Web.Core.link/1"]
    );
    // Required attr, value list ignored (Phoenix checks literals at runtime), globals.
    assert_eq!(
        problems(r#"<.flash phx-click="x" aria-label="y"><:title class="c">t</:title></.flash>"#),
        ["missing required attribute \"kind\" for component Web.Core.flash/1"]
    );
    // A root spread may supply anything required.
    assert!(problems(r#"<.flash {@all}><:title>t</:title></.flash>"#).is_empty());
    assert_eq!(
        problems(r#"<.flash kind={:info}><:title bogus="1">t</:title></.flash>"#),
        ["undefined attribute \"bogus\" in slot \"title\" for component Web.Core.flash/1"]
    );
}

#[test]
fn completion_contexts() {
    let src = br#"<.flash kind={:info} cl"#;
    let n = src.len();
    match heex::context_at(src, 0, n, 2) {
        Some(Context::Component { prefix, module, .. }) => {
            assert_eq!(prefix, "");
            assert!(module.is_none());
        }
        other => panic!("{other:?}"),
    }
    match heex::context_at(src, 0, n, 23) {
        Some(Context::Attr {
            tag,
            prefix,
            present,
            ..
        }) => {
            assert_eq!(tag, TagName::Local("flash".into()));
            assert_eq!(prefix, "cl");
            assert_eq!(present, ["kind"]);
        }
        other => panic!("{other:?}"),
    }
    let inside = br#"<.flash kind={:info}><:ti"#;
    match heex::context_at(inside, 0, inside.len(), inside.len()) {
        Some(Context::Slot {
            component, prefix, ..
        }) => {
            assert_eq!(component, Some(TagName::Local("flash".into())));
            assert_eq!(prefix, "ti");
        }
        other => panic!("{other:?}"),
    }
    let remote = br#"<Web.Core.fl"#;
    match heex::context_at(remote, 0, remote.len(), remote.len()) {
        Some(Context::Component { prefix, module, .. }) => {
            assert_eq!(prefix, "fl");
            assert_eq!(module.as_deref(), Some("Web.Core"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn heex_regions_and_tag_names() {
    let src = b"x = ~H\"\"\"\n<.flash kind={:info} />\n\"\"\"\ny = ~H\"<.link>a</.link>\"\n";
    let r = heex::regions(src, false);
    assert_eq!(r.len(), 2);
    let first = std::str::from_utf8(&src[r[0].0..r[0].1]).unwrap();
    assert!(first.contains("<.flash"), "{first:?}");
    let at = src.windows(5).position(|w| w == b"flash").unwrap() + 2;
    let (name, range) = heex::tag_name_at(src, r[0].0, r[0].1, at).unwrap();
    assert_eq!(name, TagName::Local("flash".into()));
    assert_eq!(&src[range.0 as usize..range.1 as usize], b".flash");
    assert_eq!(heex::regions(b"<div/>", true), [(0, 6)]);
}

#[test]
fn verified_routes_find_their_route() {
    let f = facts(&[
        (
            "lib/web/router.ex",
            r#"defmodule Web.Router do
  use Phoenix.Router
  get "/posts/:id", Web.PostController, :show
  get "/posts/new", Web.PostController, :new
end
"#,
        ),
        (
            "lib/web/x.ex",
            "defmodule Web.X do\n  def a(p), do: ~p\"/posts/#{p.id}\"\n  def b, do: ~p\"/posts/new?x=1\"\nend\n",
        ),
    ]);
    let hit = f.routes_for_path("/posts/#{p.id}");
    assert_eq!(hit[0].1.action.as_deref(), Some("show"));
    let hit = f.routes_for_path("/posts/new?x=1");
    assert_eq!(
        hit[0].1.action.as_deref(),
        Some("new"),
        "a literal beats a param"
    );
    assert_eq!(f.uses_of_path("/posts/:id").len(), 1);
    assert_eq!(f.uses_of_path("/posts/new").len(), 1);
}

#[test]
fn schemas_fields_assocs_and_migrations() {
    let f = facts(&[
        (
            "lib/app/post.ex",
            r#"defmodule App.Post do
  use Ecto.Schema
  @primary_key {:id, :binary_id, autogenerate: true}
  schema "posts" do
    field :title, :string
    belongs_to :author, App.User, foreign_key: :writer_id
    has_many :comments, App.Comment
    embeds_one :meta, Meta do
      field :views, :integer
    end
    timestamps(type: :utc_datetime)
  end
  def changeset(p, a), do: {p, a}
end
"#,
        ),
        (
            "priv/repo/migrations/20260101000000_create_posts.exs",
            "defmodule App.Repo.Migrations.CreatePosts do\n  use Ecto.Migration\n  def change do\n    create table(:posts) do\n      add :title, :string\n    end\n    create index(:posts, [:title])\n  end\nend\n",
        ),
    ]);
    let (_, s) = f.schema("App.Post").unwrap();
    assert_eq!(s.source.as_deref(), Some("posts"));
    let fields: Vec<(&str, &str)> = s
        .fields
        .iter()
        .map(|x| (x.name.as_str(), x.ty.as_str()))
        .collect();
    assert_eq!(
        fields,
        [
            ("title", ":string"),
            ("writer_id", ":id"), // @foreign_key_type, not the primary key's
            ("inserted_at", ":utc_datetime"),
            ("updated_at", ":utc_datetime"),
        ]
    );
    assert_eq!(s.assocs.len(), 2);
    assert_eq!(s.embeds[0].module, "App.Post.Meta");
    assert_eq!(s.changesets.len(), 1);
    let ops = f.migrations_for_table("posts");
    assert_eq!(ops.len(), 2);
    assert_eq!(ops[0].1.version, 20260101000000);
}
