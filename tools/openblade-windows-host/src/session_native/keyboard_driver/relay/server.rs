//! The Agent's pipe for one helper's relay, on the relay's own thread.
//!
//! A named pipe instance registers with the Tokio reactor as it is created,
//! so every instance is created inside the thread's own runtime
//! (`serve_on_this_thread`), never before it is entered. A thread that
//! panics anyway reports it as an error (`unwound`), so a dead relay is never
//! silent.
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    time::{Duration, Instant},
};

use openblade_windows_host::pipe::{Connection, Endpoint as Pipe};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY};

/// How long a new instance may wait for the previous one's handle to close.
const RELISTEN: Duration = Duration::from_secs(2);
const RELISTEN_POLL: Duration = Duration::from_millis(20);

/// The helper's pipe: one instance at a time, each created as the name's
/// first, so no other process can hold an instance beside it.
pub(crate) struct Instances {
    pipe: Pipe,
    next: Option<Connection>,
}

impl Instances {
    /// The next instance, once the previous one's handle has closed.
    pub(crate) async fn next(&mut self) -> io::Result<Connection> {
        if let Some(first) = self.next.take() {
            return Ok(first);
        }
        let deadline = Instant::now() + RELISTEN;
        loop {
            match self.pipe.listen_first() {
                Err(error)
                    if Instant::now() < deadline
                        && matches!(
                            error.raw_os_error().map(|code| code as u32),
                            Some(ERROR_PIPE_BUSY | ERROR_ACCESS_DENIED)
                        ) =>
                {
                    tokio::time::sleep(RELISTEN_POLL).await;
                }
                result => return result,
            }
        }
    }

    /// Whether the connected client's token is this Agent's user, session
    /// and logon. The client opens at identification level with static
    /// tracking, so this holds before anything is read.
    pub(crate) fn authorize(&self, connection: &Connection) -> bool {
        self.pipe.identity.authorize(connection).is_ok()
    }
}

/// Runs `serve` on this thread's own current-thread runtime, with the pipe
/// at `path` and its first instance created inside it. The first instance
/// fails while any instance of the name exists.
pub(crate) fn serve_on_this_thread(
    path: String,
    serve: impl AsyncFnOnce(Instances) -> io::Result<()>,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let pipe = Pipe::new(path, 1)?;
        let first = pipe.listen_first()?;
        serve(Instances {
            pipe,
            next: Some(first),
        })
        .await
    })
}

/// `work`, with a panic turned into an error.
pub(crate) fn unwound(work: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err(io::Error::other("the function-row relay thread panicked")))
}
