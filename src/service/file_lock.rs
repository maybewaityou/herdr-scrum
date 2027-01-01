//! Locks on files that others only try to get, and give up on at once or after a while.

use std::fs::{File, TryLockError};
use std::io::{self, Seek, Write};
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant};

/// How often to look whether another process has released a lock.
const POLL: Duration = Duration::from_millis(50);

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

    /// Only to see whether somebody has an exclusive lock: it keeps no other from looking.
    pub(super) fn try_shared(file: File) -> Result<Self, TryLockError> {
        file.try_lock_shared()?;
        Ok(Self(file))
    }

    /// Wait until nobody else has the lock, but no longer than `limit`: then it is still
    /// taken, [`TryLockError::WouldBlock`].
    pub(super) fn exclusive_within(file: File, limit: Duration) -> Result<Self, TryLockError> {
        let deadline = Instant::now() + limit;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self(file)),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(POLL),
                Err(error) => return Err(error),
            }
        }
    }

    /// Waits for an exclusive lock to end.
    pub(super) fn shared(file: File) -> io::Result<Self> {
        file.lock_shared()?;
        Ok(Self(file))
    }

    /// The input of a child process that is to keep the lock for as long as it runs, also if this
    /// process is killed. It has to end before this is dropped.
    pub(super) fn for_child(&self) -> io::Result<Stdio> {
        Ok(self.0.try_clone()?.into())
    }

    /// The file descriptor that keeps the lock, which a child process can inherit.
    pub(super) fn raw_fd(&self) -> std::os::unix::io::RawFd {
        use std::os::unix::io::AsRawFd;
        self.0.as_raw_fd()
    }

    /// Give the file the date of now, by the clock that also dates the changes of other files.
    pub(super) fn touch(&self) -> io::Result<()> {
        use rustix::fs::{Timespec, Timestamps, UTIME_NOW, UTIME_OMIT, futimens};
        let date = |tv_nsec| Timespec { tv_sec: 0, tv_nsec };
        let dates = Timestamps {
            last_access: date(UTIME_OMIT),
            last_modification: date(UTIME_NOW),
        };
        Ok(futimens(&self.0, &dates)?)
    }

    /// Put `text` into the file in place of what is there, for whoever finds it locked.
    pub(super) fn write(&self, text: &str) -> io::Result<()> {
        let mut file = &self.0;
        // If there is no room for the new text, the old one is gone all the same.
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(text.as_bytes())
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

    #[test]
    fn whoever_only_looks_is_in_nobodys_way() {
        let temp = tempfile::tempdir().expect("tempdir");
        let open = || File::open(temp.path()).expect("open");
        let looks = [(); 2].map(|()| FileLock::try_shared(open()).expect("nobody has it"));
        drop(looks);
        let _held = FileLock::try_exclusive(open()).expect("exclusive");
        assert!(FileLock::try_shared(open()).is_err());
    }

    #[test]
    fn a_lock_is_waited_for_but_not_forever() {
        let temp = tempfile::tempdir().expect("tempdir");
        let open = || File::open(temp.path()).expect("open");
        let held = FileLock::try_exclusive(open()).expect("exclusive");
        let refused = FileLock::exclusive_within(open(), Duration::from_millis(1));
        assert!(matches!(refused, Err(TryLockError::WouldBlock)));

        let waiting = open();
        let waits = thread::spawn(|| FileLock::exclusive_within(waiting, Duration::from_secs(60)));
        thread::sleep(Duration::from_millis(20));
        drop(held);
        let lock = waits.join().expect("no panic").expect("released");
        assert!(FileLock::try_exclusive(open()).is_err());
        drop(lock);
    }
}
