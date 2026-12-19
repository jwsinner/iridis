//! The soak (F-03a; ADR 0625).

use super::Opts;
use crate::util::Res;

/// `cargo xtask soak`.
pub fn run(_opts: &Opts, _minutes: f64) -> Res<()> {
    Err("not written yet".into())
}
