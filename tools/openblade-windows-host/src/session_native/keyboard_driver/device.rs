//! The admitted device file, as the worker and the supervisor's guardian
//! open it (managed `RazerSnapTapNativeIo` bound to
//! `admission.IsCurrent(endpoint)`): opened between two fresh admissions of
//! the endpoint, and every mutation through it repeats a fresh admission,
//! so a changed or replaced device refuses the write before it is sent. The
//! worker runs each of those admissions inside its bracket (`worker::bracket`,
//! the supervisor's admission window); the guardian's run bare, as managed's.
use openblade_platform_windows::snap_tap::driver::{
    native::OpenFault,
    protocol::Purpose,
    transport::{Checks, Io, Transport},
};

use super::{
    admission::{Admission, Endpoint, Supplier},
    worker::{Bracket, Unavailable},
};

/// A fresh admission of `endpoint` from `supplier` at each call, inside
/// `bracket`.
pub(crate) fn bound<S: Supplier + 'static>(
    supplier: S,
    endpoint: Endpoint,
    mut bracket: Bracket,
) -> Box<dyn FnMut() -> bool> {
    let mut admission = Admission::new(supplier);
    Box::new(move || bracket(&mut || admission.is_current(&endpoint)))
}

/// Admissions with nothing around them.
pub(crate) fn bare() -> Bracket {
    Box::new(|admit| admit())
}

/// The device file `open` returns for `endpoint`'s path, bound to fresh
/// admissions from `supplier`, each inside `bracket`.
pub(crate) fn open<S: Supplier + 'static, I>(
    supplier: S,
    endpoint: &Endpoint,
    bracket: Bracket,
    open: impl FnOnce(&str, Box<dyn FnMut() -> bool>) -> Result<I, OpenFault>,
) -> Result<I, Unavailable> {
    open(&endpoint.path, bound(supplier, endpoint.clone(), bracket)).map_err(|fault| Unavailable {
        native_error: match fault {
            OpenFault::Win32(code) => Some(code),
            OpenFault::AdmissionChanged => None,
        },
    })
}

/// The supervisor's guardian: its own unsubscribed device file of
/// `purpose`, independent of every worker's.
pub(crate) fn guardian<S: Supplier + 'static, I: Io>(
    supplier: S,
    endpoint: &Endpoint,
    purpose: Purpose,
    opener: impl FnOnce(&str, Box<dyn FnMut() -> bool>) -> Result<I, OpenFault>,
) -> Result<Transport<I>, Unavailable> {
    Ok(Transport::new(
        open(supplier, endpoint, bare(), opener)?,
        purpose,
        Checks::default(),
    ))
}

#[cfg(test)]
mod tests;
