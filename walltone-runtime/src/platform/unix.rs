//! Sleeping on a display connection and a pipe at the same time.

use super::Waker;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::fd::{BorrowedFd, OwnedFd};
use rustix::pipe::{pipe_with, PipeFlags};
use std::sync::Arc;
use std::time::Duration;

pub struct WakePipe {
    read: OwnedFd,
    write: Arc<OwnedFd>,
}

impl WakePipe {
    pub fn new() -> Result<Self, String> {
        let (read, write) = pipe_with(PipeFlags::NONBLOCK | PipeFlags::CLOEXEC)
            .map_err(|error| format!("could not create a pipe: {error}"))?;
        Ok(Self { read, write: Arc::new(write) })
    }

    pub fn waker(&self) -> Waker {
        let write = self.write.clone();
        // A full pipe already guarantees a wake-up.
        Arc::new(move || {
            let _ = rustix::io::write(&*write, &[1]);
        })
    }

    /// Returns whether `connection` has something to read.
    pub fn wait(&self, connection: BorrowedFd, timeout: Option<Duration>) -> Result<bool, String> {
        let mut fds =
            [PollFd::new(&connection, PollFlags::IN), PollFd::new(&self.read, PollFlags::IN)];
        let timeout = timeout.map(|t| Timespec {
            tv_sec: t.as_secs().min(86_400) as _,
            tv_nsec: t.subsec_nanos().into(),
        });
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(format!("waiting for the display server failed: {error}")),
        }
        let readable = !fds[0].revents().is_empty();
        if !fds[1].revents().is_empty() {
            let mut buffer = [0u8; 64];
            while rustix::io::read(&self.read, &mut buffer).is_ok_and(|n| n == buffer.len()) {}
        }
        Ok(readable)
    }
}
