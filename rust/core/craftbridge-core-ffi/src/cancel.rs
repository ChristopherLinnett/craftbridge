//! The handle a foreign caller keeps to stop an export, and to settle the files of one that finished as
//! its caller was cancelled.

use crate::blocking::{call_thread, off_thread};
use crate::error::CraftError;
use craftbridge_core::FinishedFiles;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

/// A standing request to stop the export a call is running. The app keeps the token it hands to
/// `request_with_progress` and cancels it when its user does: UniFFI futures cannot be cancelled, so
/// this flag is the only way to stop one.
///
/// A success is on its way to whoever asked once the engine has answered it, and a cancel in that instant
/// finds the export finished. A caller that then tells its own caller of a cancel makes its token with
/// [`CancelToken::holding_files`] and ends every call that answered with a success by exactly one of
/// [`CancelToken::keep_files`] and [`CancelToken::take_back_files`] (`craftbridge_core::FinishedFiles` says
/// what each does and what may have come between).
#[derive(uniffi::Object)]
pub struct CancelToken {
    core: craftbridge_core::CancelToken,
    /// What the last finished call of this token wrote, until its caller says what becomes of it: none on
    /// a token that holds no files.
    files: Option<Mutex<Option<FinishedFiles>>>,
}

#[uniffi::export]
impl CancelToken {
    /// A token nobody has cancelled yet.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self { core: craftbridge_core::CancelToken::new(), files: None })
    }

    /// A token nobody has cancelled yet that holds the files of a call it was given to, once that call has
    /// answered with a success, until [`CancelToken::keep_files`] or [`CancelToken::take_back_files`]. While
    /// it holds them they are listed as a running export's are, so the next start deletes them if the
    /// process is killed. The token's end keeps them, and so does the next call given the same token, once it
    /// has answered with a success.
    #[uniffi::constructor]
    pub fn holding_files() -> Arc<Self> {
        Arc::new(Self { core: craftbridge_core::CancelToken::new(), files: Some(Mutex::default()) })
    }

    /// Stop the export this token was given to, at its next progress report, or as it ends when it
    /// has made its last: a success it had come to is then answered `Cancelled` as well. Safe from any
    /// thread, and a token stays cancelled.
    pub fn cancel(&self) {
        self.core.cancel();
    }

    /// Whether [`CancelToken::cancel`] has been called.
    pub fn is_cancelled(&self) -> bool {
        self.core.is_cancelled()
    }

    /// Keep the files this token holds: the call's own caller is about to be handed its answer, which it is
    /// told of the files by only once this has answered. A failure is the call's, in place of that answer,
    /// since the next start may delete the files. With no files held it does nothing. It waits for no call of
    /// the engine. When no thread can be started for it, the `Internal` failure leaves the files with the
    /// token, so it can be asked for again.
    pub async fn keep_files(&self) -> Result<(), CraftError> {
        self.settle(call_thread(), FinishedFiles::keep).await
    }

    /// Delete the files this token holds: the call's own caller is told of a cancel, though the work had
    /// finished. A file another export finished at the same path since is that export's and stays, as does one
    /// any other writer has put there, but in the two short moments `docs/background-exports.md` names. One a
    /// running export writes is left to that export's end, and an earlier file the work replaced does not come
    /// back. A file the disk will not let go of, or will not tell from another writer's, is an `Io` failure
    /// naming it, and stays for the next start. With no files held it does nothing. It waits for no call of the
    /// engine, and can be asked for again as [`CancelToken::keep_files`] can.
    pub async fn take_back_files(&self) -> Result<(), CraftError> {
        self.settle(call_thread(), FinishedFiles::take_back).await
    }
}

impl CancelToken {
    /// The core's token, sharing this one's flag.
    pub(crate) fn core(&self) -> craftbridge_core::CancelToken {
        self.core.clone()
    }

    /// Whether this token's caller settles the files of a call that finished.
    pub(crate) const fn holds_files(&self) -> bool {
        self.files.is_some()
    }

    /// Hold `finished`, what a call of this token wrote, and let go of an earlier call's.
    pub(crate) fn hold(&self, finished: FinishedFiles) {
        drop(self.swap(Some(finished)));
    }

    fn held(&self) -> Option<MutexGuard<'_, Option<FinishedFiles>>> {
        Some(self.files.as_ref()?.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn swap(&self, files: Option<FinishedFiles>) -> Option<FinishedFiles> {
        std::mem::replace(&mut *self.held()?, files)
    }

    /// Settle the files held as `end` does, on `thread` rather than the caller's, since it writes to the disk.
    /// The token holds them still when that thread cannot be started.
    pub(crate) async fn settle(&self, thread: thread::Builder, end: fn(FinishedFiles) -> craftbridge_core::Result<()>) -> Result<(), CraftError> {
        if self.held().is_none_or(|held| held.is_none()) {
            return Ok(());
        }
        off_thread(thread, || self.swap(None), move |held| held.map_or(Ok(()), end)).await
    }
}
