//! Keeps the Logi Plugin Service away from the keypad while our program runs.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

const APP: &str = "/Applications/Utilities/LogiPluginService.app";
const CHECK: Duration = Duration::from_secs(1);

/// Stops the Logi Plugin Service, and stops it again each time Options+ starts it.
/// When this value is dropped, the service starts again, if this value ever stopped it.
/// (After a login, our program can be there before the service.)
/// A `kill -9` of our program skips that: then open the service by hand, or open Options+.
pub struct LogiPause {
    stopped_it: Arc<AtomicBool>,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl LogiPause {
    pub fn start() -> std::io::Result<Self> {
        let stopped_it = Arc::new(AtomicBool::new(terminate() > 0));
        let seen = stopped_it.clone();
        let (stop, stopped) = channel::<()>();
        let thread = std::thread::Builder::new()
            .name("logi-pause".into())
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(CHECK) {
                    if terminate() > 0 {
                        seen.store(true, Ordering::Relaxed);
                        log::info!("the Logi Plugin Service came back; stopped it again");
                    }
                }
            })?;
        Ok(Self {
            stopped_it,
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for LogiPause {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if self.stopped_it.load(Ordering::Relaxed) {
            log::info!("starting the Logi Plugin Service again");
            let _ = Command::new("/usr/bin/open")
                .args(["-g", "-a", APP])
                .status();
        }
    }
}

fn terminate() -> usize {
    let pids = pids();
    for &pid in &pids {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    pids.len()
}

/// The processes that run from the app folder of the service, also its helpers.
/// A helper has the keypad open, so the main process alone is not enough.
pub fn pids() -> Vec<i32> {
    let prefix = format!("{APP}/");
    let mut all = vec![0i32; 8192];
    let count = unsafe {
        libc::proc_listallpids(
            all.as_mut_ptr().cast(),
            std::mem::size_of_val(&all[..]) as i32,
        )
    };
    all.truncate(count.max(0) as usize);
    all.retain(|&pid| {
        let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        n > 0 && path[..n as usize].starts_with(prefix.as_bytes())
    });
    all
}
