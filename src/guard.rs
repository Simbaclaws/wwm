//! A second wwm process that watches the first one.
//!
//! A frozen process cannot help itself, and one that is closed by Windows or Task Manager cannot
//! run any code of its own. The guard waits on a pipe that only the main process holds: Windows
//! closes it however that process ends, and a byte arrives first if it ended normally.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

pub const GUARD_ARG: &str = "--guard";

const CHECK_EVERY: Duration = Duration::from_secs(1);
/// Windows itself calls a window hung after 5 seconds, so this is about 15 seconds in total
const HUNG_CHECKS: u32 = 10;

pub struct Guard(Option<Child>);

impl Guard {
    /// wwm also works without a guard, so failing to start one is not an error.
    pub fn start() -> Self {
        let child = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .arg(GUARD_ARG)
                .arg(std::process::id().to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        });
        Self(child.ok())
    }

    /// Tells the guard that all windows are restored and it has nothing to do.
    pub fn dismiss(mut self) {
        if let Some(mut pipe) = self.0.take().and_then(|mut child| child.stdin.take()) {
            let _ = pipe.write_all(&[1]);
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Ended normally: the windows are already restored
    Finished,
    /// Ended without restoring anything
    Killed,
    /// Still there, but stopped responding
    Frozen,
}

pub fn watch(pipe: impl Read + Send + 'static, is_hung: impl FnMut() -> bool) -> Outcome {
    watch_every(CHECK_EVERY, pipe, is_hung)
}

fn watch_every(
    interval: Duration,
    mut pipe: impl Read + Send + 'static,
    mut is_hung: impl FnMut() -> bool,
) -> Outcome {
    let (send, ended) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(match pipe.read_exact(&mut [0]) {
            Ok(()) => Outcome::Finished,
            Err(_) => Outcome::Killed,
        });
    });
    let mut hung_checks = 0;
    loop {
        match ended.recv_timeout(interval) {
            Ok(outcome) => return outcome,
            Err(RecvTimeoutError::Disconnected) => return Outcome::Killed,
            Err(RecvTimeoutError::Timeout) => {}
        }
        hung_checks = if is_hung() { hung_checks + 1 } else { 0 };
        if hung_checks >= HUNG_CHECKS {
            return Outcome::Frozen;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAST: Duration = Duration::from_millis(2);

    /// A main process that keeps running for longer than any test
    struct StillRunning;
    impl Read for StillRunning {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            thread::sleep(Duration::from_secs(30));
            Ok(0)
        }
    }

    #[test]
    fn a_normal_exit_needs_nothing() {
        assert_eq!(watch_every(FAST, &[1u8][..], || false), Outcome::Finished);
    }

    #[test]
    fn a_closed_pipe_means_it_was_killed() {
        assert_eq!(watch_every(FAST, &[][..], || false), Outcome::Killed);
    }

    #[test]
    fn only_an_uninterrupted_freeze_counts() {
        let mut checks = 0;
        let outcome = watch_every(FAST, StillRunning, || {
            checks += 1;
            checks != HUNG_CHECKS // recovers once, just in time
        });
        assert_eq!(outcome, Outcome::Frozen);
        assert_eq!(checks, HUNG_CHECKS * 2);
    }
}
