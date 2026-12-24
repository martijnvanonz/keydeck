//! Only one keydeck can use the keypad.

use std::fs::File;
use std::os::fd::AsRawFd;

/// The lock is free again when this value is dropped, or when the program ends in any way.
pub struct Lock(File);

impl Lock {
    /// None when another keydeck has it.
    pub fn take() -> std::io::Result<Option<Self>> {
        Self::take_file(&std::env::temp_dir().join("keydeck.lock"))
    }

    fn take_file(path: &std::path::Path) -> std::io::Result<Option<Self>> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        // SAFETY: the file is open.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(Self(file)));
        }
        match std::io::Error::last_os_error() {
            e if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            e => Err(e),
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // To close the file is not enough: a program that starts at this moment still has it open.
        // SAFETY: the file is open.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_can_have_the_lock() {
        let path = std::env::temp_dir().join(format!("keydeck-test-{}.lock", std::process::id()));
        let first = Lock::take_file(&path).unwrap();
        assert!(first.is_some());
        assert!(Lock::take_file(&path).unwrap().is_none());
        drop(first);
        assert!(Lock::take_file(&path).unwrap().is_some());
        std::fs::remove_file(path).unwrap();
    }
}
