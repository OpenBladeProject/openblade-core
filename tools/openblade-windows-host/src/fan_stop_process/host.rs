//! The owner role's Windows host (slice 5c-2's `WindowsHost`), composed for
//! the run the shell holds.
//!
//! [`Owner::execute`](super::owner::Owner::execute) makes the host from the
//! request it then passes to `stop`, so the host's run root is named by
//! the request's operation, and the one clock made here is both the host's
//! (its sampler worker's) and the one `stop` reads: managed `Assess`
//! requires the capture stamps and the sampler ages to share the owner's
//! clock. `stop` still refuses a host whose run is another, before
//! anything is opened.

use crate::fan_stop_host::{AdapterChannel, MonotonicClock, Shell, TemperatureSource, WindowsHost};
use crate::fan_stop_owner::StopRequest;

/// The host for `request`'s run over the shell's signals, the 07/8C
/// `channel` and the `temperatures` factory, with the clock `stop` must
/// read. It performs no I/O.
pub fn windows_host<A, F, T>(
    request: &StopRequest,
    shell: Shell,
    channel: A,
    temperatures: F,
) -> (WindowsHost<A, F>, MonotonicClock)
where
    A: AdapterChannel,
    F: FnMut() -> T,
    T: TemperatureSource,
{
    let clock = MonotonicClock::new();
    let host = WindowsHost::new(request.operation, clock, shell, channel, temperatures);
    (host, clock)
}
