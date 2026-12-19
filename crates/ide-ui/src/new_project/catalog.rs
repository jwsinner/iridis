//! Packages offered before anything is typed (ADR 0482): a short list of widely used
//! Hex packages, grouped like start.spring.io groups its dependencies, so the common
//! choices are one click away with no network. Descriptions are ours. Versions, the
//! requirement and whether a package has an Igniter installer always come from hex.pm
//! when it is picked.

/// One suggested package.
pub struct Suggestion {
    /// Hex package name.
    pub name: &'static str,
    /// One line, ours.
    pub about: &'static str,
    /// `only:` for a plain dependency (empty: all environments).
    pub only: &'static [&'static str],
    /// False: `runtime: false` (tools that are not part of the release).
    pub runtime: bool,
}

/// Groups of suggestions.
pub const GROUPS: &[(&str, &[Suggestion])] = &[
    (
        "Background jobs and data",
        &[
            Suggestion {
                name: "oban",
                about: "Background jobs backed by your database",
                only: &[],
                runtime: true,
            },
            Suggestion {
                name: "ecto_sql",
                about: "SQL databases through Ecto (Phoenix adds it with a database)",
                only: &[],
                runtime: true,
            },
            Suggestion {
                name: "ash",
                about: "Declarative resources and actions",
                only: &[],
                runtime: true,
            },
        ],
    ),
    (
        "HTTP and APIs",
        &[
            Suggestion {
                name: "req",
                about: "HTTP client with batteries included",
                only: &[],
                runtime: true,
            },
            Suggestion {
                name: "jason",
                about: "Fast JSON encoding and decoding",
                only: &[],
                runtime: true,
            },
            Suggestion {
                name: "absinthe",
                about: "GraphQL server",
                only: &[],
                runtime: true,
            },
        ],
    ),
    (
        "Testing",
        &[
            Suggestion {
                name: "mox",
                about: "Mocks defined by behaviours",
                only: &["test"],
                runtime: true,
            },
            Suggestion {
                name: "ex_machina",
                about: "Test data factories",
                only: &["test"],
                runtime: true,
            },
            Suggestion {
                name: "stream_data",
                about: "Property-based testing and data generation",
                only: &["dev", "test"],
                runtime: true,
            },
            Suggestion {
                name: "phoenix_test",
                about: "One API for LiveView and controller tests",
                only: &["test"],
                runtime: true,
            },
        ],
    ),
    (
        "Code quality",
        &[
            Suggestion {
                name: "credo",
                about: "Static analysis with a focus on consistency",
                only: &["dev", "test"],
                runtime: false,
            },
            Suggestion {
                name: "dialyxir",
                about: "Mix tasks for the Dialyzer type checker",
                only: &["dev", "test"],
                runtime: false,
            },
            Suggestion {
                name: "sobelow",
                about: "Security checks for Phoenix",
                only: &["dev", "test"],
                runtime: false,
            },
        ],
    ),
];
