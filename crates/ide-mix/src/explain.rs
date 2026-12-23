//! Plain-language explanations of common Elixir errors (N-01; ADRs 0693–0695).
//!
//! [`explain`] takes what the compiler, the language server or the test VM said (a
//! [`Report`]) and returns a short [`Explanation`]: a title, one paragraph in plain words,
//! links to the guide and the API page, and, where it is clearly safe, a one-line
//! [`Fix`] the user can preview and apply.
//!
//! - **Structured first:** a runtime error is recognised by its exception module
//!   (`KeyError`, `FunctionClauseError`), which the ExUnit formatter sends as data. A
//!   compiler or Expert diagnostic carries only text, so it is recognised by the stable
//!   phrases Elixir 1.19 and 1.20 use (`missing terminator: end`, `is undefined or
//!   private`), anywhere in the message, so a `** (TokenMissingError) …` header or a code
//!   snippet around it changes nothing. The phrases are tested against real output
//!   captured from both versions (`tests/explain/`).
//! - **Lazy:** nothing here runs on the diagnostics path. The UI calls [`explain`] when it
//!   shows one diagnostic or one failure; one call is a few substring searches over one
//!   message (microseconds).
//! - **Fixes only where safe:** a [`Fix`] replaces one word-bounded occurrence of a name
//!   on the reported line with a name the *compiler* suggested (`String.upcse` →
//!   `String.upcase`, `Pipes.shout` → `Learn.Pipes.shout`), or prefixes an unused
//!   variable with `_`. Nothing else is rewritten; everything else gets an explanation and,
//!   for some, an example to compare with.
//! - **The record:** an [`Explanation`] is keyed on its [`Topic`], whose
//!   [`key`](Topic::key) is a stable string (`function_clause`, `missing_terminator`). It
//!   is looked up from the [`Report`] alone and carries no display text beyond its own
//!   title and paragraph: the UI composes the popover or card from the original message
//!   and the record, so later layers (O-02's suspect location, confidence and previewed
//!   fixes) attach to the same key without changing this format. `fixes` is a list, best
//!   first.
//! - **Words are ours.** The texts are written for this crate; they link to the Elixir
//!   documentation (Apache-2.0) rather than quote it.

use std::ops::Range;

pub use crate::new_project::learn::Link;

/// What went wrong, for the UI and for tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topic {
    /// `FunctionClauseError`, or the type checker's "incompatible types given to".
    FunctionClause,
    /// `MatchError` (no `^` in the code).
    Match,
    /// A pinned variable (`^x`) did not match, or has no value.
    Pin,
    /// `CaseClauseError`.
    CaseClause,
    /// An undefined or private function (`UndefinedFunctionError`, "undefined function").
    UndefinedFunction,
    /// A module that does not exist, often a missing alias.
    UndefinedModule,
    /// `%Name{}` for a module with no struct.
    UndefinedStruct,
    /// `missing terminator: end` (or another closing delimiter).
    MissingTerminator,
    /// `unexpected reserved word: end`.
    UnexpectedEnd,
    /// `KeyError`, or the type checker's "unknown key".
    KeyError,
    /// `undefined variable "x"`.
    UndefinedVariable,
    /// `variable "x" is unused`.
    UnusedVariable,
    /// `Protocol.UndefinedError` (`Enumerable`, `String.Chars`, …).
    Protocol,
    /// `ArithmeticError`.
    Arithmetic,
    /// An `==` assertion failed (ExUnit).
    Assertion,
    /// Phoenix's `NoRouteError`.
    NoRoute,
}

impl Topic {
    /// Every topic, in declaration order.
    pub const ALL: [Topic; 16] = [
        Topic::FunctionClause,
        Topic::Match,
        Topic::Pin,
        Topic::CaseClause,
        Topic::UndefinedFunction,
        Topic::UndefinedModule,
        Topic::UndefinedStruct,
        Topic::MissingTerminator,
        Topic::UnexpectedEnd,
        Topic::KeyError,
        Topic::UndefinedVariable,
        Topic::UnusedVariable,
        Topic::Protocol,
        Topic::Arithmetic,
        Topic::Assertion,
        Topic::NoRoute,
    ];

    /// The stable key of the error kind (`function_clause`, `missing_terminator`): what
    /// other records (O-02's suspect locations and fixes, settings, telemetry) key on.
    /// Never renamed once shipped.
    pub fn key(self) -> &'static str {
        match self {
            Topic::FunctionClause => "function_clause",
            Topic::Match => "match",
            Topic::Pin => "pin_mismatch",
            Topic::CaseClause => "case_clause",
            Topic::UndefinedFunction => "undefined_function",
            Topic::UndefinedModule => "undefined_module",
            Topic::UndefinedStruct => "undefined_struct",
            Topic::MissingTerminator => "missing_terminator",
            Topic::UnexpectedEnd => "unexpected_end",
            Topic::KeyError => "key_error",
            Topic::UndefinedVariable => "undefined_variable",
            Topic::UnusedVariable => "unused_variable",
            Topic::Protocol => "protocol_not_implemented",
            Topic::Arithmetic => "arithmetic",
            Topic::Assertion => "assertion",
            Topic::NoRoute => "no_route",
        }
    }

    /// The topic whose [`key`](Self::key) is `key`.
    pub fn from_key(key: &str) -> Option<Topic> {
        Topic::ALL.into_iter().find(|t| t.key() == key)
    }
}

/// What was reported.
#[derive(Clone, Copy, Debug)]
pub enum Report<'a> {
    /// A compiler or language-server diagnostic: its message, as sent.
    Diagnostic {
        /// The message (all lines).
        message: &'a str,
    },
    /// An exception raised at run time (a test failure).
    Exception {
        /// The exception module as `inspect/1` writes it (`KeyError`,
        /// `ExUnit.AssertionError`).
        module: &'a str,
        /// `Exception.message/1`; for an `ExUnit.AssertionError`, the assertion's own
        /// message (`match (=) failed`).
        message: &'a str,
        /// The code involved, when known: the assertion's code, or the source line of
        /// the frame that raised. Used to tell a `^` pin from a plain mismatch.
        code: Option<&'a str>,
    },
}

/// A safe, one-line edit: replace `find` with `replace` on the reported line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    /// What the fix does, as a button label ("Use String.upcase").
    pub label: String,
    /// The text to find on the line (it must occur once, as a whole name).
    pub find: String,
    /// What replaces it.
    pub replace: String,
}

impl Fix {
    /// Where the fix applies on `line` and its new text: `None` unless `find` occurs
    /// exactly once there, not inside a longer name.
    pub fn locate(&self, line: &str) -> Option<Range<usize>> {
        let mut found = None;
        let mut from = 0;
        while let Some(i) = line[from..].find(&self.find) {
            let at = from + i;
            let end = at + self.find.len();
            let before = line[..at].chars().next_back();
            let after = line[end..].chars().next();
            // A name boundary on each side where the found text is a name there.
            let bounded = !(self.find.starts_with(is_name_char)
                && before.is_some_and(|c| is_name_char(c) || c == '.' || c == ':'))
                && !(self.find.ends_with(is_name_char) && after.is_some_and(is_name_char));
            if bounded {
                if found.is_some() {
                    return None;
                }
                found = Some(at..end);
            }
            from = at + self.find.len().max(1);
        }
        found
    }

    /// `line` with the fix applied, if it applies.
    pub fn apply(&self, line: &str) -> Option<String> {
        let r = self.locate(line)?;
        Some(format!(
            "{}{}{}",
            &line[..r.start],
            self.replace,
            &line[r.end..]
        ))
    }
}

/// The explanation of one error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explanation {
    /// What went wrong.
    pub topic: Topic,
    /// One line ("There is no module Welcome").
    pub title: String,
    /// One paragraph, plain words, Markdown code spans for code.
    pub body: String,
    /// A short example of the right shape, when one helps more than words.
    pub example: Option<&'static str>,
    /// The guide page first, then the API page.
    pub docs: Vec<Link>,
    /// Safe edits of the reported line, best first; empty unless the compiler named the
    /// right text. A list so that more candidates (O-02's previewed fixes) fit the same
    /// record; today there is at most one.
    pub fixes: Vec<Fix>,
}

const fn link(label: &'static str, url: &'static str) -> Link {
    Link { label, url }
}

/// Explains `r`, or `None` when it is not one of the errors this module knows.
pub fn explain(r: &Report<'_>) -> Option<Explanation> {
    match *r {
        Report::Diagnostic { message } => diagnostic(message),
        Report::Exception {
            module,
            message,
            code,
        } => exception(module, message, code),
    }
}

// ---- compiler and language-server diagnostics -------------------------------------------

fn diagnostic(m: &str) -> Option<Explanation> {
    if let Some(t) = after(m, "missing terminator: ") {
        let t = t.split_whitespace().next().unwrap_or("end");
        return Some(missing_terminator(t));
    }
    if m.contains("unexpected reserved word: end") {
        return Some(unexpected_end());
    }
    if let Some(name) = between(m, "undefined variable ^", ".")
        .or_else(|| between(m, "undefined variable ^", "\n"))
        .or_else(|| after(m, "undefined variable ^").map(first_word))
    {
        return Some(pin_undefined(name));
    }
    if let Some(name) = between(m, "undefined variable \"", "\"") {
        return Some(undefined_variable(name));
    }
    if let Some(name) = between(m, "variable \"", "\" is unused") {
        return Some(unused_variable(name));
    }
    if let Some(name) = between(m, ".__struct__/1 is undefined, cannot expand struct ", ".")
        .or_else(|| after(m, "cannot expand struct ").map(first_word))
    {
        return Some(undefined_struct(name));
    }
    if let Some(mfa) = between(m, "undefined function ", " (") {
        return Some(undefined_local(mfa));
    }
    if let Some(module) = between(m, "(module ", " is not available") {
        let call = m.split_whitespace().next().unwrap_or_default();
        return Some(undefined_module(module, call, &suggestions(m)));
    }
    if let Some(mfa) = between(m, "", " is undefined or private") {
        return Some(undefined_remote(
            mfa.trim_start_matches("function "),
            &suggestions(m),
        ));
    }
    if let Some(key) = between(m, "unknown key .", " in expression") {
        let ty = after(m, "does not have the given key:")
            .and_then(|r| r.lines().map(str::trim).find(|l| !l.is_empty()));
        return Some(key_error(&format!(":{key}"), ty, true));
    }
    if let Some(f) = between(m, "incompatible types given to ", ":") {
        return Some(function_clause(f, true));
    }
    None
}

// ---- runtime exceptions -----------------------------------------------------------------

fn exception(module: &str, m: &str, code: Option<&str>) -> Option<Explanation> {
    let pinned = code.is_some_and(|c| c.contains('^'));
    match module {
        "FunctionClauseError" => {
            let f = after(m, "no function clause matching in ").map_or("the function", first_word);
            Some(function_clause(f, false))
        }
        "MatchError" if pinned => Some(pin_mismatch()),
        "MatchError" => Some(match_error(value_of(m))),
        "CaseClauseError" if pinned => Some(pin_mismatch()),
        "CaseClauseError" => Some(case_clause()),
        "UndefinedFunctionError" => {
            if let Some(module) = between(m, "(module ", " is not available") {
                let call = between(m, "function ", " is undefined").unwrap_or_default();
                return Some(undefined_module(module, call, &suggestions(m)));
            }
            let mfa = between(m, "function ", " is undefined").unwrap_or("the function");
            Some(undefined_remote(mfa, &suggestions(m)))
        }
        "KeyError" => {
            let key = between(m, "key ", " not found").unwrap_or("the key");
            let map = m.contains(" not found in");
            Some(key_error(key, map.then(|| value_of(m)).flatten(), false))
        }
        "Protocol.UndefinedError" => {
            let protocol = between(m, "protocol ", " not implemented").unwrap_or("A protocol");
            let ty = after(m, " not implemented for ")
                .map(|t| {
                    let end = [". ", "\n", " ("]
                        .iter()
                        .filter_map(|e| t.find(e))
                        .min()
                        .unwrap_or(t.len());
                    t[..end].trim().trim_end_matches('.')
                })
                .unwrap_or("this type");
            Some(protocol_error(protocol, ty))
        }
        "ArithmeticError" => Some(arithmetic()),
        "ExUnit.AssertionError" if m.contains("variables were pinned") || pinned => {
            Some(pin_mismatch())
        }
        "ExUnit.AssertionError" if m.trim_start().starts_with("Assertion with == failed") => {
            Some(assertion())
        }
        "Phoenix.Router.NoRouteError" => {
            let route = between(m, "no route found for ", " (").unwrap_or("this request");
            let router = between(m, " (", ")").unwrap_or("the router");
            Some(no_route(route, router))
        }
        _ => None,
    }
}

// ---- the explanations -------------------------------------------------------------------

fn function_clause(f: &str, typed: bool) -> Explanation {
    let (title, body) = if typed {
        (
            format!("These arguments can never match `{f}`"),
            format!(
                "The type checker compared this call with the clauses of `{f}` and none of \
                 them accepts arguments of these types, so the call would raise \
                 `FunctionClauseError` when it runs. The warning lists the types given and \
                 the ones each clause expects; the part between `-` signs is what does not \
                 fit. Pass a value of an accepted shape, or add a clause for this one."
            ),
        )
    } else {
        (
            format!("No clause of `{f}` matched"),
            format!(
                "`{f}` is defined by one or more clauses, each with a pattern (and maybe a \
                 `when` guard) for its arguments. Elixir tried them from top to bottom and \
                 none matched the arguments of this call. Compare the arguments with each \
                 clause's head: a different tuple tag, a missing map key or a guard that is \
                 false is the usual cause. Call it with arguments it accepts, or add a \
                 clause for this case."
            ),
        )
    };
    Explanation {
        topic: Topic::FunctionClause,
        title,
        body,
        example: Some(
            "def area({:square, side}), do: side * side\ndef area({:circle, r}), do: 3.14159 * r * r",
        ),
        docs: vec![
            link(
                "Guide: Function definition",
                "https://hexdocs.pm/elixir/modules-and-functions.html#function-definition",
            ),
            if typed {
                link(
                    "Reference: Types",
                    "https://hexdocs.pm/elixir/gradual-set-theoretic-types.html",
                )
            } else {
                link(
                    "FunctionClauseError",
                    "https://hexdocs.pm/elixir/FunctionClauseError.html",
                )
            },
        ],
        fixes: Vec::new(),
    }
}

fn match_error(value: Option<&str>) -> Explanation {
    let error_tuple = value.is_some_and(|v| v.starts_with("{:error"));
    let shown = value.map_or(String::new(), |v| format!(" Here it was `{}`.", short(v)));
    let tail = if error_tuple {
        " That is an error tuple: the call failed, and the code assumed it would succeed. \
         Use `case` (or `with`) to handle `{:error, reason}` too."
    } else {
        " A common case is `{:ok, result} = some_call()` when the call returned \
         `{:error, reason}`: use `case` or `with` to handle every result it can return."
    };
    Explanation {
        topic: Topic::Match,
        title: "The value didn't match the pattern".into(),
        body: format!(
            "`=` matches the value on its right against the pattern on its left, and \
             raises `MatchError` when their shapes differ.{shown}{tail}"
        ),
        example: Some(
            "case File.read(path) do\n  {:ok, contents} -> contents\n  {:error, reason} -> handle(reason)\nend",
        ),
        docs: vec![
            link(
                "Guide: Pattern matching",
                "https://hexdocs.pm/elixir/pattern-matching.html",
            ),
            link("MatchError", "https://hexdocs.pm/elixir/MatchError.html"),
        ],
        fixes: Vec::new(),
    }
}

const PIN_DOCS: [Link; 1] = [link(
    "Guide: The pin operator",
    "https://hexdocs.pm/elixir/pattern-matching.html#the-pin-operator",
)];

fn pin_mismatch() -> Explanation {
    Explanation {
        topic: Topic::Pin,
        title: "A pinned variable didn't match".into(),
        body: "In a pattern, `^name` means \"the value `name` already has\": it compares \
               instead of binding a new variable. The pattern only matches when the value \
               equals that existing one, and here it didn't (ExUnit lists the pinned \
               values). Check which value is wrong; if you meant to take the new value, \
               drop the `^`."
            .into(),
        example: Some(
            "expected = 1\n^expected = 1   # matches\n^expected = 2   # MatchError\nother = 2       # binds other",
        ),
        docs: PIN_DOCS.to_vec(),
        fixes: Vec::new(),
    }
}

fn pin_undefined(name: &str) -> Explanation {
    Explanation {
        topic: Topic::Pin,
        title: format!("`^{name}` has no value to compare with"),
        body: format!(
            "`^{name}` uses the value `{name}` already has, but no variable `{name}` is bound \
             before this pattern. Bind it first (`{name} = ...`), pass it in as an \
             argument, or drop the `^` if you meant to bind a new variable here."
        ),
        example: None,
        docs: PIN_DOCS.to_vec(),
        fixes: Vec::new(),
    }
}

fn case_clause() -> Explanation {
    Explanation {
        topic: Topic::CaseClause,
        title: "No `case` branch matched".into(),
        body: "`case` tries each pattern from top to bottom and raises `CaseClauseError` \
               when none matches the value (shown in the message). Add a branch for this \
               value, or a catch-all `_ ->` branch at the end for everything else. A branch \
               with `^` compares with an existing value instead of binding a new one."
            .into(),
        example: Some("case result do\n  {:ok, value} -> value\n  _other -> :unexpected\nend"),
        docs: vec![
            link(
                "Guide: case",
                "https://hexdocs.pm/elixir/case-cond-and-if.html#case",
            ),
            link(
                "CaseClauseError",
                "https://hexdocs.pm/elixir/CaseClauseError.html",
            ),
        ],
        fixes: Vec::new(),
    }
}

const FUNCTION_DOCS: [Link; 2] = [
    link(
        "Guide: Modules and functions",
        "https://hexdocs.pm/elixir/modules-and-functions.html",
    ),
    link(
        "UndefinedFunctionError",
        "https://hexdocs.pm/elixir/UndefinedFunctionError.html",
    ),
];

fn undefined_local(mfa: &str) -> Explanation {
    let (_, name, arity) = split_mfa(mfa);
    Explanation {
        topic: Topic::UndefinedFunction,
        title: format!("`{mfa}` isn't defined here"),
        body: format!(
            "Elixir looked for a function `{name}` taking {arity} in this module and in what \
             it imports, and found none. Check the spelling and the number of arguments \
             (`{name}/1` and `{name}/2` are different functions), define it with `def` or \
             `defp` in this module, or call it with its module's name, like \
             `Other.{name}(...)`."
        ),
        example: None,
        docs: FUNCTION_DOCS.to_vec(),
        fixes: Vec::new(),
    }
}

fn undefined_remote(mfa: &str, suggested: &[&str]) -> Explanation {
    let (module, name, arity) = split_mfa(mfa);
    let module = module.unwrap_or("The module");
    let same_arity: Vec<&str> = suggested
        .iter()
        .copied()
        .filter(|s| s.rsplit_once('/').map(|(_, a)| a) == mfa.rsplit_once('/').map(|(_, a)| a))
        .collect();
    let hint = match suggested {
        [] => String::new(),
        s => format!(
            " The compiler suggests {}.",
            s.iter()
                .map(|x| format!("`{x}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let fix = match same_arity.as_slice() {
        [one] => one.rsplit_once('/').map(|(new, _)| Fix {
            label: format!("Use {module}.{new}"),
            find: format!(".{name}"),
            replace: format!(".{new}"),
        }),
        _ => None,
    };
    Explanation {
        topic: Topic::UndefinedFunction,
        title: format!("`{mfa}` doesn't exist"),
        body: format!(
            "`{module}` has no public function `{name}` taking {arity}. It may be misspelled, \
             take a different number of arguments, or be private: a `defp` function can only \
             be called from inside its own module.{hint}"
        ),
        example: None,
        docs: FUNCTION_DOCS.to_vec(),
        fixes: fix.into_iter().collect(),
    }
}

fn undefined_module(module: &str, call: &str, suggested: &[&str]) -> Explanation {
    // "Did you mean: Learn.Pipes.shout/1" for "Pipes.shout/1": the module the alias is for.
    let call_fun = call.strip_prefix(module).unwrap_or("");
    let full = suggested
        .iter()
        .filter_map(|s| s.strip_suffix(call_fun).filter(|_| !call_fun.is_empty()))
        .filter(|full| full.ends_with(&format!(".{module}")))
        .collect::<Vec<_>>();
    let (hint, fix) = match full.as_slice() {
        [one] => (
            format!(
                " The compiler found `{one}`, which is probably the one you mean: write \
                 `{one}` in full, or add `alias {one}` at the top of this module and keep \
                 writing `{module}`."
            ),
            call_fun.split_once('/').map(|(fun, _)| Fix {
                label: format!("Write {one}"),
                find: format!("{module}{fun}"),
                replace: format!("{one}{fun}"),
            }),
        ),
        _ => (
            " Check the spelling, and that the module is in a file Mix compiles (under \
             `lib/`) or comes from a dependency listed in `mix.exs`."
                .to_owned(),
            None,
        ),
    };
    Explanation {
        topic: Topic::UndefinedModule,
        title: format!("There is no module `{module}`"),
        body: format!(
            "Elixir can't find a module named `{module}`. Module names are always used in \
             full: a module defined as `MyApp.{module}` is not `{module}` unless the module \
             that uses it says `alias MyApp.{module}` first.{hint}"
        ),
        example: None,
        docs: vec![
            link(
                "Guide: alias",
                "https://hexdocs.pm/elixir/alias-require-and-import.html#alias",
            ),
            link(
                "UndefinedFunctionError",
                "https://hexdocs.pm/elixir/UndefinedFunctionError.html",
            ),
        ],
        fixes: fix.into_iter().collect(),
    }
}

fn undefined_struct(name: &str) -> Explanation {
    Explanation {
        topic: Topic::UndefinedStruct,
        title: format!("There is no struct `{name}`"),
        body: format!(
            "`%{name}{{}}` needs a module named `{name}` that defines a struct with \
             `defstruct`. Check the module's name (in full, or with an `alias`, as for any \
             module) and that it has a `defstruct` line. If both are right, two modules may \
             be using each other's structs while they compile."
        ),
        example: Some(
            "defmodule MyApp.Person do\n  defstruct name: nil, age: 0\nend\n\n%MyApp.Person{name: \"Ada\"}",
        ),
        docs: vec![
            link("Guide: Structs", "https://hexdocs.pm/elixir/structs.html"),
            link(
                "defstruct/1",
                "https://hexdocs.pm/elixir/Kernel.html#defstruct/1",
            ),
        ],
        fixes: Vec::new(),
    }
}

fn missing_terminator(t: &str) -> Explanation {
    let t = t.trim_matches(|c: char| c == '"' || c == '\'');
    let (title, body, example) = if t == "end" {
        (
            "A `do` block is missing its `end`".to_owned(),
            "Every `do` (in `defmodule`, `def`, `if`, `case`, …) needs a matching `end`, \
             and so does every `fn`. Elixir reached the end of the file with one still \
             open. The message points at the opening it could not close (\"unclosed \
             delimiter\"): look below it for the block that lost its `end`, usually the last \
             one you edited. An `end` goes at the same indentation as the line with its `do`."
                .to_owned(),
            Some("def hello(name) do\n  \"Hello, \" <> name\nend"),
        )
    } else {
        (
            format!("A `{t}` is missing"),
            format!(
                "Something was opened and never closed: Elixir expected `{t}` before the end \
                 of the file (or of the enclosing block). The message points at the opening \
                 that is still open (\"unclosed delimiter\"). Brackets, quotes and \
                 `do`/`end` must pair up, inner ones closed first."
            ),
            None,
        )
    };
    Explanation {
        topic: Topic::MissingTerminator,
        title,
        body,
        example,
        docs: vec![link(
            "Guide: do/end blocks",
            "https://hexdocs.pm/elixir/optional-syntax.html",
        )],
        fixes: Vec::new(),
    }
}

fn unexpected_end() -> Explanation {
    Explanation {
        topic: Topic::UnexpectedEnd,
        title: "This `end` has no `do` to close".into(),
        body: "There is one `end` too many here, or a `do` went missing above it. The \
               compiler's hint names the `end` it suspects, going by indentation. Check that \
               each `defmodule`, `def`, `if` and `case` above has its `do` (an `fn` has no \
               `do`, but still exactly one `end`), and remove the extra `end`."
            .into(),
        example: None,
        docs: vec![link(
            "Guide: do/end blocks",
            "https://hexdocs.pm/elixir/optional-syntax.html",
        )],
        fixes: Vec::new(),
    }
}

fn key_error(key: &str, map: Option<&str>, typed: bool) -> Explanation {
    let close = map.and_then(|m| closest_key(key, m));
    let mut body = if typed {
        format!(
            "The type checker knows which keys this map has (the warning lists them), and \
             `{key}` is not one of them, so `map.key` here would raise `KeyError` when it \
             runs."
        )
    } else if map.is_some() {
        format!(
            "`map.key` and `Map.fetch!/2` insist that the key exists, and raise `KeyError` \
             when it doesn't. The map in the message has no `{key}`."
        )
    } else {
        format!(
            "The update syntax `%{{map | key: value}}` only changes keys the map already \
             has, and this one has no `{key}`. Use `Map.put/3` to add a key."
        )
    };
    match close {
        Some(c) => body.push_str(&format!(" Did you mean `{c}`?")),
        None => body.push_str(
            " Check the spelling, and whether the key is an atom (`:name`) or a string \
             (`\"name\"`): they are different keys.",
        ),
    }
    if !typed {
        body.push_str(" If the key may be missing, `Map.get(map, key, default)` never raises.");
    }
    Explanation {
        topic: Topic::KeyError,
        title: format!("The map has no key `{key}`"),
        body,
        example: None,
        docs: vec![
            link(
                "Guide: Maps",
                "https://hexdocs.pm/elixir/keywords-and-maps.html",
            ),
            link("Map.get/3", "https://hexdocs.pm/elixir/Map.html#get/3"),
        ],
        fixes: Vec::new(),
    }
}

fn undefined_variable(name: &str) -> Explanation {
    Explanation {
        topic: Topic::UndefinedVariable,
        title: format!("`{name}` isn't defined"),
        body: format!(
            "There is no variable `{name}` at this point. A variable exists from where it is \
             bound (a function argument, `=` or a pattern) to the end of that block, so check \
             the spelling and where it was set. Variables set inside an `if` or `case` stay \
             inside it: return the value instead. To call a function with no arguments, \
             write `{name}()`."
        ),
        example: None,
        docs: vec![link(
            "Guide: Pattern matching",
            "https://hexdocs.pm/elixir/pattern-matching.html",
        )],
        fixes: Vec::new(),
    }
}

fn unused_variable(name: &str) -> Explanation {
    Explanation {
        topic: Topic::UnusedVariable,
        title: format!("`{name}` is never used"),
        body: format!(
            "The variable `{name}` gets a value but nothing reads it. It is only a warning, \
             but it often means a typo or a forgotten step. If you really don't need it, \
             start its name with an underscore, `_{name}`: then Elixir knows it is on \
             purpose."
        ),
        example: None,
        docs: vec![link(
            "Reference: Naming conventions",
            "https://hexdocs.pm/elixir/naming-conventions.html",
        )],
        fixes: vec![Fix {
            label: format!("Rename to _{name}"),
            find: name.to_owned(),
            replace: format!("_{name}"),
        }],
    }
}

fn protocol_error(protocol: &str, ty: &str) -> Explanation {
    let body = match protocol {
        "Enumerable" => format!(
            "`Enum` functions and `for` need something enumerable: a list, a map, a range or \
             a stream. They were given a value of type `{ty}` (shown in the message). Check \
             what the step before returns: passing `{{:ok, list}}` instead of `list` is a \
             common cause."
        ),
        "String.Chars" => format!(
            "String interpolation (`\"#{{value}}\"`) and `to_string/1` turn a value into \
             text, which works for strings, numbers, atoms and lists but not for a `{ty}`. \
             Use `inspect(value)` to show any value as text."
        ),
        p => format!(
            "`{p}` is a protocol: a function that works differently per data type, and only \
             for the types that implement it. `{ty}` doesn't. Check the value passed (it is \
             in the message), or implement the protocol for it with `defimpl`."
        ),
    };
    Explanation {
        topic: Topic::Protocol,
        title: format!("`{protocol}` doesn't work with `{ty}`"),
        body,
        example: None,
        docs: vec![
            link(
                "Guide: Protocols",
                "https://hexdocs.pm/elixir/protocols.html",
            ),
            link(
                "Protocol.UndefinedError",
                "https://hexdocs.pm/elixir/Protocol.UndefinedError.html",
            ),
        ],
        fixes: Vec::new(),
    }
}

fn arithmetic() -> Explanation {
    Explanation {
        topic: Topic::Arithmetic,
        title: "Math on something that isn't a number".into(),
        body: "`+`, `-`, `*` and `/` only work on numbers, and one side here was something \
               else, often a string such as `\"1\"` or `nil`. Elixir never converts for you: \
               read numbers from text with `String.to_integer/1` or `Integer.parse/1`, and \
               join strings with `<>`."
            .into(),
        example: None,
        docs: vec![
            link(
                "Guide: Basic arithmetic",
                "https://hexdocs.pm/elixir/basic-types.html#basic-arithmetic",
            ),
            link(
                "ArithmeticError",
                "https://hexdocs.pm/elixir/ArithmeticError.html",
            ),
        ],
        fixes: Vec::new(),
    }
}

fn assertion() -> Explanation {
    Explanation {
        topic: Topic::Assertion,
        title: "The two sides of `==` differ".into(),
        body: "The test asserted that two values are equal, and they aren't. ExUnit shows \
               both: `left` is the value of the expression left of `==` (in the Learn \
               Elixir exercises, what your function returned) and `right` the value on the \
               right. The highlighted parts are where they differ. Mind the types too: \
               `1 == \"1\"` is false."
            .into(),
        example: None,
        docs: vec![link(
            "ExUnit: assert/1",
            "https://hexdocs.pm/ex_unit/ExUnit.Assertions.html#assert/1",
        )],
        fixes: Vec::new(),
    }
}

fn no_route(route: &str, router: &str) -> Explanation {
    Explanation {
        topic: Topic::NoRoute,
        title: format!("No route for `{route}`"),
        body: format!(
            "`{router}` has no route matching this method and path. Add one to the router, \
             such as `get \"/hello/:name\", HelloController, :show`, and check the path's \
             spelling and that the route uses this method (`get`, `post`, …). `mix \
             phx.routes` lists every route the router has."
        ),
        example: None,
        docs: vec![link(
            "Guide: Routing",
            "https://hexdocs.pm/phoenix/routing.html",
        )],
        fixes: Vec::new(),
    }
}

// ---- reading messages -------------------------------------------------------------------

fn after<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.find(prefix).map(|i| &s[i + prefix.len()..])
}

fn between<'a>(s: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    let rest = if prefix.is_empty() {
        s
    } else {
        after(s, prefix)?
    };
    let v = &rest[..rest.find(suffix)?];
    (!v.is_empty() && !v.contains('\n')).then_some(v)
}

fn first_word(s: &str) -> &str {
    s.split(|c: char| c.is_whitespace() || c == ',')
        .next()
        .unwrap_or(s)
        .trim_end_matches(['.', ')'])
}

/// `Mod.fun/2` → (`Some("Mod")`, `fun`, "2 arguments").
fn split_mfa(mfa: &str) -> (Option<&str>, &str, String) {
    let (call, arity) = mfa.rsplit_once('/').unwrap_or((mfa, "?"));
    let (module, name) = match call.rsplit_once('.') {
        Some((m, f)) => (Some(m), f),
        None => (None, call),
    };
    let arity = match arity {
        "0" => "no arguments".to_owned(),
        "1" => "one argument".to_owned(),
        a => format!("{a} arguments"),
    };
    (module, name, arity)
}

/// The `* name/arity` lines after "Did you mean:".
fn suggestions(m: &str) -> Vec<&str> {
    let Some(rest) = after(m, "Did you mean:") else {
        return Vec::new();
    };
    rest.lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("* "))
        .map(str::trim)
        .collect()
}

/// The inspected value after "value:" / "in:" (the first non-empty line after it).
fn value_of(m: &str) -> Option<&str> {
    let rest = after(m, ":\n").or_else(|| after(m, "value: "))?;
    rest.lines().map(str::trim).find(|l| !l.is_empty())
}

fn short(v: &str) -> String {
    const MAX: usize = 60;
    if v.chars().count() <= MAX {
        return v.to_owned();
    }
    let mut s: String = v.chars().take(MAX).collect();
    s.push('…');
    s
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '?' || c == '!'
}

/// A key of the inspected map `map` one or two edits away from `key` (`:nmae` → `:name`).
fn closest_key(key: &str, map: &str) -> Option<String> {
    let bare = key.trim_start_matches(':').trim_matches('"');
    let inner = map.strip_prefix("%{")?.strip_suffix('}')?;
    let mut best: Option<(usize, String)> = None;
    for part in inner.split(", ") {
        let k = match part.split_once(": ") {
            Some((k, _)) if !k.contains(' ') && !k.contains('"') => format!(":{k}"),
            _ => match part.split_once(" => ") {
                Some((k, _)) => k.to_owned(),
                None => continue,
            },
        };
        let d = distance(bare, k.trim_start_matches(':').trim_matches('"'));
        if d > 0 && d <= 2 && best.as_ref().is_none_or(|(b, _)| d < *b) {
            best = Some((d, k));
        }
    }
    best.map(|(_, k)| k)
}

/// Optimal string alignment distance (a swap of two letters is one edit).
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    #[test]
    fn topic_keys_are_unique_and_round_trip() {
        let mut keys: Vec<&str> = Topic::ALL.iter().map(|t| t.key()).collect();
        for t in Topic::ALL {
            assert_eq!(Topic::from_key(t.key()), Some(t));
        }
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), Topic::ALL.len());
    }

    use super::*;

    #[test]
    fn fixes_touch_one_whole_name() {
        let f = Fix {
            label: String::new(),
            find: "greeting".into(),
            replace: "_greeting".into(),
        };
        assert_eq!(
            f.apply("  def hello(name, greeting), do: \"Hello, \" <> name")
                .as_deref(),
            Some("  def hello(name, _greeting), do: \"Hello, \" <> name")
        );
        assert_eq!(
            f.apply("def hello(greetings)"),
            None,
            "inside a longer name"
        );
        assert_eq!(
            f.apply("def f(greeting, :greeting)").as_deref(),
            Some("def f(_greeting, :greeting)")
        );
        assert_eq!(
            f.apply("def f({greeting, greeting})"),
            None,
            "twice: ambiguous"
        );
        let g = Fix {
            label: String::new(),
            find: ".upcse".into(),
            replace: ".upcase".into(),
        };
        assert_eq!(
            g.apply("  def shout(name), do: name |> String.upcse()")
                .as_deref(),
            Some("  def shout(name), do: name |> String.upcase()")
        );
        assert_eq!(g.apply("String.upcsed(x)"), None);
    }

    #[test]
    fn close_keys() {
        assert_eq!(
            closest_key(":nmae", "%{name: \"Ada\"}").as_deref(),
            Some(":name")
        );
        assert_eq!(
            closest_key("\"aples\"", "%{\"apples\" => 3, \"pears\" => 0}").as_deref(),
            Some("\"apples\"")
        );
        assert_eq!(closest_key(":zzz", "%{name: \"Ada\"}"), None);
        assert_eq!(distance("nmae", "name"), 1);
    }
}
