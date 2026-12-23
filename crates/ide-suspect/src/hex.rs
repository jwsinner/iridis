//! The Hex package a well-known module belongs to (ADR 0855): for "module X is not
//! available" when X is a package's main module and `mix.exs` does not list the package.
//!
//! A fixed table of the main modules of common packages (their names on hex.pm), longest
//! prefix first; a module not in it gets no dependency fix. Labelled likely: another
//! package could define a module of the same name.

/// (module prefix, package), longest prefixes first where they overlap.
const PACKAGES: &[(&str, &str)] = &[
    ("Phoenix.LiveDashboard", "phoenix_live_dashboard"),
    ("Phoenix.LiveView", "phoenix_live_view"),
    ("Phoenix.Component", "phoenix_live_view"),
    ("Phoenix.HTML", "phoenix_html"),
    ("Phoenix.PubSub", "phoenix_pubsub"),
    ("Phoenix.Ecto", "phoenix_ecto"),
    ("Phoenix", "phoenix"),
    ("Ecto.Adapters.SQL", "ecto_sql"),
    ("Ecto.Adapters.Postgres", "ecto_sql"),
    ("Ecto.Migration", "ecto_sql"),
    ("Ecto.Migrator", "ecto_sql"),
    ("Ecto", "ecto"),
    ("Postgrex", "postgrex"),
    ("MyXQL", "myxql"),
    ("Exqlite", "exqlite"),
    ("Plug.Cowboy", "plug_cowboy"),
    ("Plug", "plug"),
    ("Bandit", "bandit"),
    ("Jason", "jason"),
    ("Poison", "poison"),
    ("Req", "req"),
    ("Finch", "finch"),
    ("Mint", "mint"),
    ("Tesla", "tesla"),
    ("HTTPoison", "httpoison"),
    ("Decimal", "decimal"),
    ("Timex", "timex"),
    ("Tz", "tz"),
    ("Bcrypt", "bcrypt_elixir"),
    ("Argon2", "argon2_elixir"),
    ("Pbkdf2", "pbkdf2_elixir"),
    ("Swoosh", "swoosh"),
    ("Oban", "oban"),
    ("Absinthe", "absinthe"),
    ("NimbleCSV", "nimble_csv"),
    ("NimbleParsec", "nimble_parsec"),
    ("NimbleOptions", "nimble_options"),
    ("NimblePool", "nimble_pool"),
    ("Floki", "floki"),
    ("Mox", "mox"),
    ("ExMachina", "ex_machina"),
    ("Faker", "faker"),
    ("StreamData", "stream_data"),
    ("ExUnitProperties", "stream_data"),
    ("Gettext", "gettext"),
    ("Earmark", "earmark"),
    ("Joken", "joken"),
    ("JOSE", "jose"),
    ("Guardian", "guardian"),
    ("Cachex", "cachex"),
    ("Redix", "redix"),
    ("Quantum", "quantum"),
    ("Benchee", "benchee"),
    ("Broadway", "broadway"),
    ("GenStage", "gen_stage"),
    ("Flow", "flow"),
    ("CAStore", "castore"),
    ("SweetXml", "sweet_xml"),
    ("YamlElixir", "yaml_elixir"),
    ("Nx", "nx"),
    ("Explorer", "explorer"),
    ("Igniter", "igniter"),
    ("Bypass", "bypass"),
    ("Mimic", "mimic"),
    ("Wallaby", "wallaby"),
    ("Ueberauth", "ueberauth"),
    ("Hammer", "hammer"),
    ("Credo", "credo"),
    ("Dialyxir", "dialyxir"),
    ("Telemetry.Metrics", "telemetry_metrics"),
    ("Swoosh", "swoosh"),
];

/// The package whose main module `module` is (or is under).
pub fn package_of(module: &str) -> Option<&'static str> {
    PACKAGES
        .iter()
        .filter(|(m, _)| module == *m || module.starts_with(&format!("{m}.")))
        .max_by_key(|(m, _)| m.len())
        .map(|(_, p)| *p)
}

#[cfg(test)]
mod tests {
    #[test]
    fn longest_prefix_wins() {
        assert_eq!(super::package_of("Jason"), Some("jason"));
        assert_eq!(
            super::package_of("Phoenix.LiveView.Socket"),
            Some("phoenix_live_view")
        );
        assert_eq!(super::package_of("Ecto.Migration"), Some("ecto_sql"));
        assert_eq!(super::package_of("Jasonx"), None);
        assert_eq!(super::package_of("Shop.Cart"), None);
    }
}
