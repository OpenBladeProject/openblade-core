//! An in-memory CPU temperature helper for the reader's tests: managed's
//! frames over a duplex stream, a stop the test can observe and an exit the
//! test confirms. It launches no process.
use super::Host;
use openblade_windows_host::cpu_worker::{Exit, PrivateChild};
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex},
    sync::watch,
    time::Instant,
};

/// Managed `CpuTemperatureReplyStatus`.
pub(in super::super) const UNAVAILABLE: i32 = 0;
pub(in super::super) const VALUE: i32 = 1;
pub(in super::super) const READY: i32 = 2;
pub(in super::super) const TERMINAL: i32 = 3;

/// The helper's side of one child.
pub(in super::super) struct Helper {
    peer: DuplexStream,
    stopped: watch::Receiver<Option<Instant>>,
    exit: watch::Sender<Exit>,
}

impl Helper {
    /// The next request's sequence, or None at the end of the stream.
    pub(in super::super) async fn request(&mut self) -> Option<i64> {
        let mut frame = [0; 8];
        self.peer.read_exact(&mut frame).await.ok()?;
        Some(i64::from_le_bytes(frame))
    }

    /// Answers with managed's frame. A reader that discarded the stream
    /// receives nothing.
    pub(in super::super) async fn reply(&mut self, sequence: i64, status: i32, milli: i32) {
        self.send(frame(sequence, status, milli)).await;
    }

    /// Writes `frame` as the reply, whatever it holds.
    pub(in super::super) async fn send(&mut self, frame: [u8; 20]) {
        let _ = self.peer.write_all(&frame).await;
    }

    /// Reads one request and answers it.
    pub(in super::super) async fn answer(&mut self, status: i32, milli: i32) -> i64 {
        let sequence = self.request().await.expect("a request");
        self.reply(sequence, status, milli).await;
        sequence
    }

    /// Whether the reader asked this child to stop.
    pub(in super::super) fn stop_requested(&self) -> bool {
        self.stopped.borrow().is_some()
    }

    /// Waits until the reader asks this child to stop.
    pub(in super::super) async fn stopped(&mut self) {
        let _ = self.stopped.wait_for(Option::is_some).await;
    }

    /// The original process handle signals.
    pub(in super::super) fn exit(&self) {
        self.exit.send_replace(Exit::Confirmed);
    }

    /// Closes the stream before the exit is observed, as a helper that
    /// dies mid-read.
    pub(in super::super) fn close(&mut self) {
        self.peer = duplex(1).0;
    }
}

/// A managed reply frame.
pub(in super::super) fn frame(sequence: i64, status: i32, milli: i32) -> [u8; 20] {
    let mut frame = [0; 20];
    frame[..4].copy_from_slice(&0x3154_5043_u32.to_le_bytes());
    frame[4..12].copy_from_slice(&sequence.to_le_bytes());
    frame[12..16].copy_from_slice(&status.to_le_bytes());
    frame[16..].copy_from_slice(&milli.to_le_bytes());
    frame
}

/// One child and the helper behind it.
pub(in super::super) fn child() -> (PrivateChild<DuplexStream>, Helper) {
    let (io, peer) = duplex(64);
    let (stop, stopped) = watch::channel(None);
    let (exit, exited) = watch::channel(Exit::Pending);
    (
        PrivateChild {
            io,
            stop,
            exit: exited,
        },
        Helper {
            peer,
            stopped,
            exit,
        },
    )
}

/// A helper that answers Ready, then each reading in milli-Celsius, then
/// Unavailable, and exits once it is asked to stop.
pub(in super::super) fn serving(readings: Vec<i32>) -> PrivateChild<DuplexStream> {
    let (child, mut helper) = child();
    let mut stop = helper.stopped.clone();
    tokio::spawn(async move {
        let mut readings = VecDeque::from(readings);
        tokio::select! {
            () = async {
                let mut ready = false;
                // A real helper exits when its input ends.
                while let Some(sequence) = helper.request().await {
                    let (status, milli) = if ready {
                        readings.pop_front().map_or((UNAVAILABLE, 0), |milli| (VALUE, milli))
                    } else {
                        ready = true;
                        (READY, 0)
                    };
                    helper.reply(sequence, status, milli).await;
                }
            } => {}
            _ = stop.wait_for(Option::is_some) => {}
        }
        helper.exit();
    });
    child
}

/// The children a reader attaches, in order, and how many it attached.
#[derive(Clone, Default)]
pub(in super::super) struct Children {
    queue: Arc<Mutex<VecDeque<io::Result<PrivateChild<DuplexStream>>>>>,
    attached: Arc<AtomicUsize>,
}

impl Children {
    pub(in super::super) fn push(&self, child: io::Result<PrivateChild<DuplexStream>>) {
        self.queue.lock().unwrap().push_back(child);
    }

    pub(in super::super) fn attached(&self) -> usize {
        self.attached.load(Ordering::SeqCst)
    }

    /// A reader over these children. Attaching with none left fails.
    pub(in super::super) fn host(&self) -> Host {
        let children = self.clone();
        Host::new(move || {
            children.attached.fetch_add(1, Ordering::SeqCst);
            children
                .queue
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(io::ErrorKind::NotFound.into()))
        })
    }
}

/// A reader over one helper serving `readings`.
pub(in super::super) fn serving_host(readings: Vec<i32>) -> Host {
    let children = Children::default();
    children.push(Ok(serving(readings)));
    children.host()
}
