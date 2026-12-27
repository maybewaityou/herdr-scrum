//! Locks on files that others only try to get, and give up on.

use std::fs::{File, TryLockError};
use std::io;

/// A lock on a file, until this is dropped.
///
/// Closing the file would not always release it: a child process that another
/// thread is just starting has a copy of the file until it runs its program.
/// Whoever tries the lock in that moment would find it taken by nobody.
#[derive(Debug)]
pub struct FileLock(File);

impl FileLock {
    pub(super) fn try_exclusive(file: File) -> Result<Self, TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }

    /// Waits for an exclusive lock to end.
    pub(super) fn shared(file: File) -> io::Result<Self> {
        file.lock_shared()?;
        Ok(Self(file))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_the_file_does_not_keep_the_lock() {
        let temp = tempfile::tempdir().expect("tempdir");
        let open = || File::open(temp.path()).expect("open");
        let locks: [fn(File) -> FileLock; 2] = [
            |file| FileLock::try_exclusive(file).expect("exclusive"),
            |file| FileLock::shared(file).expect("shared"),
        ];
        for lock in locks {
            let file = open();
            // As a child process has it that is just being started.
            let _copy = file.try_clone().expect("copy");
            let held = lock(file);
            assert!(FileLock::try_exclusive(open()).is_err());
            drop(held);
            FileLock::try_exclusive(open()).expect("released");
        }
    }
}
