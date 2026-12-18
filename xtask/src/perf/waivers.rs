//! `perf/waivers.toml`: accepted, temporary regressions (tickets.md §3.5), and
//! `cargo xtask perf check-waivers`.
//!
//! ```toml
//! [[waiver]]
//! benchmark = "ide-index::instr_reparse::reparse::small"  # a benchmark id, or:
//! # metric = "edit.open"   fixture = "large-file-10k"   os = "windows"   (a budget)
//! allow_pct = 4.0          # regression (benchmarks) or overrun of the threshold (budgets)
//!                          #   tolerated, in percent
//! ticket = "B-02"          # the ticket that will remove the regression
//! reason = "rope rebalancing lands in B-02; costs 3% until then"
//! created = 2026-12-18
//! expires = 2027-01-17     # at most 30 days after `created`
//! ```
//!
//! A waiver is active from `created` to `expires`, inclusive. An expired waiver fails
//! `check-waivers` (and so CI) until it is removed or the regression is fixed.

use std::path::Path;

use serde::Deserialize;

use crate::util::{Date, Os, Res};

/// Longest allowed waiver, in days.
pub const MAX_DAYS: i64 = 30;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWaiver {
    #[serde(default)]
    benchmark: Option<String>,
    #[serde(default)]
    metric: Option<String>,
    #[serde(default)]
    fixture: Option<String>,
    #[serde(default)]
    os: Option<Os>,
    allow_pct: f64,
    ticket: String,
    reason: String,
    created: toml::value::Datetime,
    expires: toml::value::Datetime,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaiverFile {
    #[serde(default)]
    waiver: Vec<RawWaiver>,
}

/// What a waiver covers.
#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    /// A benchmark id (instruction count or wall-clock).
    Benchmark(String),
    /// A budget: metric, and optionally fixture and OS (absent = any).
    Budget {
        /// Metric name.
        metric: String,
        /// Fixture, or any.
        fixture: Option<String>,
        /// OS, or any.
        os: Option<Os>,
    },
}

/// One validated waiver.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiver {
    /// What is waived.
    pub subject: Subject,
    /// Tolerated regression or overrun, percent.
    pub allow_pct: f64,
    /// Ticket that removes the regression.
    pub ticket: String,
    /// Why.
    pub reason: String,
    /// First active day.
    pub created: Date,
    /// Last active day.
    pub expires: Date,
}

impl Waiver {
    /// Whether the waiver is in force on `today`.
    pub fn active(&self, today: Date) -> bool {
        self.created <= today && today <= self.expires
    }
}

/// All waivers in the file.
#[derive(Clone, Debug, Default)]
pub struct Waivers {
    /// Entries in file order.
    pub entries: Vec<Waiver>,
}

fn toml_date(d: &toml::value::Datetime, field: &str, who: &str) -> Res<Date> {
    match (&d.date, &d.time) {
        (Some(date), None) => Date::from_ymd(
            i64::from(date.year),
            u32::from(date.month),
            u32::from(date.day),
        )
        .ok_or_else(|| format!("{who}: invalid {field} date")),
        _ => Err(format!(
            "{who}: {field} must be a plain date like 2026-12-18"
        )),
    }
}

fn valid_ticket(t: &str) -> bool {
    // A-02, B-07, A-10b, ...
    let b = t.as_bytes();
    b.len() >= 4
        && b[0].is_ascii_uppercase()
        && b[1] == b'-'
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && b[4..].iter().all(|c| c.is_ascii_lowercase())
}

impl Waivers {
    /// Parses waivers and checks the schema rules (not expiry; see [`Waivers::expired`]).
    pub fn parse(text: &str) -> Res<Waivers> {
        let file: WaiverFile = toml::from_str(text).map_err(|e| format!("waivers.toml: {e}"))?;
        let mut entries = Vec::new();
        let mut errs = Vec::new();
        for (i, w) in file.waiver.into_iter().enumerate() {
            let who = format!("waiver #{} ({})", i + 1, w.ticket);
            let subject = match (w.benchmark, w.metric) {
                (Some(b), None) if w.fixture.is_none() && w.os.is_none() => Subject::Benchmark(b),
                (None, Some(metric)) => Subject::Budget {
                    metric,
                    fixture: w.fixture,
                    os: w.os,
                },
                _ => {
                    errs.push(format!(
                        "{who}: set exactly one of `benchmark` or `metric` (fixture/os go with metric)"
                    ));
                    continue;
                }
            };
            if !valid_ticket(&w.ticket) {
                errs.push(format!("{who}: ticket must look like A-02 or A-10b"));
            }
            if w.reason.trim().is_empty() {
                errs.push(format!("{who}: reason is required"));
            }
            if !w.allow_pct.is_finite() || w.allow_pct <= 0.0 {
                errs.push(format!("{who}: allow_pct must be > 0"));
            }
            let dates = toml_date(&w.created, "created", &who)
                .and_then(|c| Ok((c, toml_date(&w.expires, "expires", &who)?)));
            let (created, expires) = match dates {
                Ok(d) => d,
                Err(e) => {
                    errs.push(e);
                    continue;
                }
            };
            if expires < created {
                errs.push(format!("{who}: expires before it is created"));
            } else if expires.days - created.days > MAX_DAYS {
                errs.push(format!(
                    "{who}: waivers last at most {MAX_DAYS} days (created {created}, expires {expires})"
                ));
            }
            entries.push(Waiver {
                subject,
                allow_pct: w.allow_pct,
                ticket: w.ticket,
                reason: w.reason,
                created,
                expires,
            });
        }
        if errs.is_empty() {
            Ok(Waivers { entries })
        } else {
            Err(format!("waivers.toml is invalid:\n  {}", errs.join("\n  ")))
        }
    }

    /// Loads `perf/waivers.toml` from `root`.
    pub fn load(root: &Path) -> Res<Waivers> {
        let path = root.join("perf/waivers.toml");
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Waivers::parse(&text)
    }

    /// Waivers past their expiry on `today`.
    pub fn expired(&self, today: Date) -> Vec<&Waiver> {
        self.entries.iter().filter(|w| today > w.expires).collect()
    }

    /// The active waiver for benchmark `id` tolerating `regression_pct`, if any.
    pub fn for_benchmark(&self, id: &str, regression_pct: f64, today: Date) -> Option<&Waiver> {
        self.entries.iter().find(|w| {
            w.active(today)
                && matches!(&w.subject, Subject::Benchmark(b) if b == id)
                && regression_pct <= w.allow_pct
        })
    }

    /// The active waiver for a budget overrun of `overrun_pct`, if any.
    pub fn for_budget(
        &self,
        metric: &str,
        fixture: &str,
        os: Os,
        overrun_pct: f64,
        today: Date,
    ) -> Option<&Waiver> {
        self.entries.iter().find(|w| {
            w.active(today)
                && overrun_pct <= w.allow_pct
                && match &w.subject {
                    Subject::Budget {
                        metric: m,
                        fixture: f,
                        os: o,
                    } => {
                        m == metric
                            && f.as_deref().is_none_or(|f| f == fixture)
                            && o.is_none_or(|o| o == os)
                    }
                    Subject::Benchmark(_) => false,
                }
        })
    }
}

/// `cargo xtask perf check-waivers [--today YYYY-MM-DD]`.
pub fn check(root: &Path, today: Date) -> Res<()> {
    let w = Waivers::load(root)?;
    let expired = w.expired(today);
    if !expired.is_empty() {
        let list: Vec<String> = expired
            .iter()
            .map(|w| {
                format!(
                    "{} ({:?}) expired {}: fix the regression or remove the waiver",
                    w.ticket, w.subject, w.expires
                )
            })
            .collect();
        return Err(format!(
            "expired waivers on {today}:\n  {}",
            list.join("\n  ")
        ));
    }
    for x in &w.entries {
        let left = x.expires.days - today.days;
        if left <= 7 {
            println!("note: waiver for {} expires in {left} day(s)", x.ticket);
        }
    }
    println!(
        "perf/waivers.toml: {} waiver(s), none expired",
        w.entries.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        Date::parse(s).unwrap()
    }

    const ONE: &str = r#"
[[waiver]]
benchmark = "ide-perf::instr_markers::selftest::sample.kib16"
allow_pct = 3.0
ticket = "A-02"
reason = "test"
created = 2026-12-18
expires = 2027-01-17
"#;

    #[test]
    fn active_window_and_expiry() {
        let w = Waivers::parse(ONE).unwrap();
        let id = "ide-perf::instr_markers::selftest::sample.kib16";
        assert!(w.for_benchmark(id, 2.0, d("2026-12-18")).is_some());
        assert!(w.for_benchmark(id, 2.0, d("2027-01-17")).is_some());
        assert!(w.for_benchmark(id, 2.0, d("2027-01-18")).is_none());
        assert!(w.for_benchmark(id, 3.5, d("2026-12-20")).is_none());
        assert!(w.expired(d("2027-01-17")).is_empty());
        assert_eq!(w.expired(d("2027-01-18")).len(), 1);
    }

    #[test]
    fn check_fails_on_expired() {
        let dir = std::env::temp_dir().join(format!("xtask-waivers-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("perf")).unwrap();
        std::fs::write(dir.join("perf/waivers.toml"), ONE).unwrap();
        assert!(check(&dir, d("2027-01-01")).is_ok());
        let err = check(&dir, d("2027-02-01")).unwrap_err();
        assert!(err.contains("expired"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_long_or_malformed_waivers() {
        let long = ONE.replace("2027-01-17", "2027-01-18");
        assert!(
            Waivers::parse(&long)
                .unwrap_err()
                .contains("at most 30 days")
        );
        let both = ONE.replace("allow_pct", "metric = \"a.b\"\nallow_pct");
        assert!(Waivers::parse(&both).unwrap_err().contains("exactly one"));
        let ticket = ONE.replace("\"A-02\"", "\"fix later\"");
        assert!(Waivers::parse(&ticket).unwrap_err().contains("ticket"));
        let datetime = ONE.replace("created = 2026-12-18", "created = 2026-12-18T10:00:00Z");
        assert!(
            Waivers::parse(&datetime)
                .unwrap_err()
                .contains("plain date")
        );
    }

    #[test]
    fn budget_waivers_match_optional_fields() {
        let text = r#"
[[waiver]]
metric = "edit.open"
os = "windows"
allow_pct = 10.0
ticket = "B-02"
reason = "x"
created = 2026-12-18
expires = 2026-12-31
"#;
        let w = Waivers::parse(text).unwrap();
        let t = d("2026-12-20");
        assert!(
            w.for_budget("edit.open", "any", Os::Windows, 5.0, t)
                .is_some()
        );
        assert!(
            w.for_budget("edit.open", "any", Os::Linux, 5.0, t)
                .is_none()
        );
        assert!(
            w.for_budget("edit.open", "any", Os::Windows, 11.0, t)
                .is_none()
        );
    }

    #[test]
    fn the_repository_waivers_are_valid() {
        Waivers::load(&crate::util::root()).unwrap();
    }
}
