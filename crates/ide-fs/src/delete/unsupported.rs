//! Platforms without a trash implementation: every trash is unavailable, so the user is
//! asked before a permanent delete.

use std::io;
use std::path::{Path, PathBuf};

use super::TrashError;

#[derive(Clone, Debug)]
pub(super) struct Imp;

impl Imp {
    pub(super) fn system() -> Imp {
        Imp
    }

    pub(super) fn put(
        &self,
        _abs: &Path,
        _is_dir: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), TrashError> {
        Err(TrashError::Unavailable(
            "this system has no trash Iridis can use".into(),
        ))
    }

    pub(super) fn restore_fallback(
        &self,
        _item: &super::TrashedItem,
        _dest: &Path,
        e: io::Error,
    ) -> io::Result<()> {
        Err(e)
    }
}
