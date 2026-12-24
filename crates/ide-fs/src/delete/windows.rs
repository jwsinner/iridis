//! The Recycle Bin through `IFileOperation` (ADR 1090).
//!
//! - **Which drives.** Only fixed drives have a Recycle Bin that `IFileOperation` uses;
//!   on network shares and removable drives Windows deletes permanently. Those are
//!   `Unavailable` before anything is touched, so the user is asked.
//! - **Trash.** `DeleteItem` with `FOFX_RECYCLEONDELETE`, no UI except Windows' own
//!   warning when an item would be destroyed rather than recycled (`FOF_WANTNUKEWARNING`,
//!   for an item too big for the bin). The progress sink's `PostDeleteItem` gives the
//!   recycled item (`C:\$Recycle.Bin\<SID>\$Rxxxxxx.ext`); none means it was destroyed.
//! - **Restore.** A rename of the `$R` item back (same volume), then its `$I` record is
//!   removed so the bin does not list it. If the rename is refused, `IFileOperation`
//!   moves it instead.
//!
//! The `windows` crate and these features are already in the build through gpui.

// HOT-OK: cold path, once per delete. The sink's slot is a Mutex because COM objects must be
// Send + Sync; it is only ever touched on the calling thread, during PerformOperations.
#![allow(clippy::disallowed_types)]

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOTE};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows_core::{HRESULT, HSTRING, PCWSTR, Ref, implement};

use super::TrashError;

#[derive(Clone, Debug)]
pub(super) struct Imp;

/// COM for this thread while it lives (the calls run on a background thread).
struct Com(bool);

impl Com {
    fn init() -> Com {
        // SAFETY: plain COM initialisation; balanced in `drop` when it succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Com(hr.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful `CoInitializeEx` above, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// What `PostDeleteItem` reported: the recycled item's path (`None`: destroyed), or the
/// delete's error.
type Outcome = Arc<Mutex<Option<Result<Option<PathBuf>, HRESULT>>>>;

#[implement(IFileOperationProgressSink)]
struct Sink {
    out: Outcome,
}

/// The file-system path of a shell item.
fn item_path(item: &IShellItem) -> Option<PathBuf> {
    // SAFETY: `GetDisplayName` returns a CoTaskMem string we own and free here.
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s.map(PathBuf::from)
    }
}

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> windows_core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _hr: HRESULT) -> windows_core::Result<()> {
        Ok(())
    }
    fn PreRenameItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _name: &PCWSTR,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _name: &PCWSTR,
        _hr: HRESULT,
        _created: Ref<IShellItem>,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _name: &PCWSTR,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _name: &PCWSTR,
        _hr: HRESULT,
        _created: Ref<IShellItem>,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _name: &PCWSTR,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        _dest: Ref<IShellItem>,
        _name: &PCWSTR,
        _hr: HRESULT,
        _created: Ref<IShellItem>,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn PreDeleteItem(&self, _flags: u32, _item: Ref<IShellItem>) -> windows_core::Result<()> {
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _flags: u32,
        _item: Ref<IShellItem>,
        hr: HRESULT,
        created: Ref<IShellItem>,
    ) -> windows_core::Result<()> {
        let r = if hr.is_ok() {
            Ok(created.as_ref().and_then(item_path))
        } else {
            Err(hr)
        };
        if let Ok(mut o) = self.out.lock() {
            *o = Some(r);
        }
        Ok(())
    }
    fn PreNewItem(
        &self,
        _flags: u32,
        _dest: Ref<IShellItem>,
        _name: &PCWSTR,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _flags: u32,
        _dest: Ref<IShellItem>,
        _name: &PCWSTR,
        _template: &PCWSTR,
        _attrs: u32,
        _hr: HRESULT,
        _item: Ref<IShellItem>,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _total: u32, _done: u32) -> windows_core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows_core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows_core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows_core::Result<()> {
        Ok(())
    }
}

fn unavailable(why: impl Into<String>) -> TrashError {
    TrashError::Unavailable(why.into())
}

/// Whether `abs` is on a network drive (a mapped drive letter included): a program on
/// another machine can use its files (ADR 1185).
pub(crate) fn is_remote_drive(abs: &Path) -> bool {
    let mut root = [0u16; 1024];
    // SAFETY: the buffer is ours and its length is passed with it.
    if unsafe { GetVolumePathNameW(&HSTRING::from(abs), &mut root) }.is_err() {
        return false;
    }
    // SAFETY: `root` is NUL-terminated by `GetVolumePathNameW`.
    (unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }) == DRIVE_REMOTE
}

/// Fixed drives only: elsewhere Windows would delete permanently without a Recycle Bin.
fn check_drive(abs: &Path) -> Result<(), TrashError> {
    let mut root = [0u16; 1024];
    // SAFETY: the buffer is ours and its length is passed with it.
    unsafe { GetVolumePathNameW(&HSTRING::from(abs), &mut root) }
        .map_err(|e| unavailable(format!("its drive cannot be found ({})", e.message())))?;
    // SAFETY: `root` is NUL-terminated by `GetVolumePathNameW`.
    let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if kind != DRIVE_FIXED {
        return Err(unavailable(
            "it is on a network or removable drive, which has no Recycle Bin",
        ));
    }
    Ok(())
}

/// The `$I` record beside a recycled `$R` item.
fn info_of(trashed: &Path) -> Option<PathBuf> {
    let name = trashed.file_name()?.to_str()?;
    let rest = name.strip_prefix("$R")?;
    Some(trashed.with_file_name(format!("$I{rest}")))
}

impl Imp {
    pub(super) fn system() -> Imp {
        Imp
    }

    pub(super) fn put(
        &self,
        abs: &Path,
        _is_dir: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), TrashError> {
        check_drive(abs)?;
        let _com = Com::init();
        let out: Outcome = Arc::new(Mutex::new(None));
        let fail = |e: windows_core::Error| {
            unavailable(format!(
                "Windows could not move it to the Recycle Bin ({})",
                e.message()
            ))
        };
        // SAFETY: COM calls on interfaces created here, on this thread, with live arguments.
        let aborted = unsafe {
            let op: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(fail)?;
            op.SetOperationFlags(
                FOF_ALLOWUNDO
                    | FOF_NOCONFIRMATION
                    | FOF_SILENT
                    | FOF_NOERRORUI
                    | FOFX_EARLYFAILURE
                    | FOF_WANTNUKEWARNING
                    | FOFX_RECYCLEONDELETE,
            )
            .map_err(fail)?;
            let item: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(abs), None).map_err(fail)?;
            let sink: IFileOperationProgressSink = Sink { out: out.clone() }.into();
            op.DeleteItem(&item, &sink).map_err(fail)?;
            op.PerformOperations().map_err(fail)?;
            op.GetAnyOperationsAborted()
                .map(|b| b.as_bool())
                .unwrap_or(false)
        };
        let outcome = out.lock().ok().and_then(|mut o| o.take());
        match outcome {
            Some(Ok(Some(trashed))) => {
                let info = info_of(&trashed);
                Ok((trashed, info))
            }
            Some(Ok(None)) if std::fs::symlink_metadata(abs).is_err() => {
                Err(TrashError::DeletedPermanently)
            }
            Some(Err(hr)) => Err(unavailable(format!(
                "Windows could not move it to the Recycle Bin ({})",
                windows_core::Error::from(hr).message()
            ))),
            _ if aborted => Err(unavailable(
                "Windows cancelled moving it to the Recycle Bin",
            )),
            _ => Err(unavailable("Windows did not move it to the Recycle Bin")),
        }
    }

    /// The rename back was refused: let the shell move it (it knows the bin's rules).
    pub(super) fn restore_fallback(
        &self,
        item: &super::TrashedItem,
        dest: &Path,
        e: io::Error,
    ) -> io::Result<()> {
        let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else {
            return Err(e);
        };
        let _com = Com::init();
        let shell = |err: windows_core::Error| io::Error::other(err.message());
        // SAFETY: COM calls on interfaces created here, on this thread, with live arguments.
        unsafe {
            let op: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(shell)?;
            op.SetOperationFlags(
                FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOFX_EARLYFAILURE,
            )
            .map_err(shell)?;
            let from: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(item.trashed.as_path()), None)
                    .map_err(shell)?;
            let to: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(parent), None).map_err(shell)?;
            op.MoveItem(&from, &to, &HSTRING::from(name), None)
                .map_err(shell)?;
            op.PerformOperations().map_err(shell)?;
        }
        if std::fs::symlink_metadata(dest).is_ok() {
            Ok(())
        } else {
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_record_name() {
        assert_eq!(
            info_of(Path::new(r"C:\$Recycle.Bin\S-1\$RAB12CD.ex")),
            Some(PathBuf::from(r"C:\$Recycle.Bin\S-1\$IAB12CD.ex"))
        );
        assert_eq!(info_of(Path::new(r"C:\x\other.ex")), None);
    }
}
