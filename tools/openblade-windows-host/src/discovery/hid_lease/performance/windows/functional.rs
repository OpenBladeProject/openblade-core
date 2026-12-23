//! The Windows source of functional discovery (`super::super::functional`).
//! It shares the process pool and the retirement of every firmware lease. No
//! worker calls it yet.
use super::{Lease, NativePort};
use crate::discovery::{
    hid_lease::{
        Descriptor, LeaseSource, performance::functional::ProbeSource, windows::MetadataHandle,
    },
    windows::WindowsMetadata,
};
use openblade_platform_windows::control_hid::HidAccess;
use std::io;

impl ProbeSource for WindowsMetadata {
    type Port = NativePort;

    fn open(&self, path: &str) -> io::Result<NativePort> {
        let handle = MetadataHandle::open(path, HidAccess::ReadWriteOrMetadata)?;
        Ok(NativePort {
            lease: Some(Lease {
                operation: None,
                handle,
            }),
            // `Probe` verifies the candidate. The port's own check, which
            // admits the reviewed usage pair, refuses without an identity.
            identity: None,
            #[cfg(feature = "service-lighting-v1")]
            matrix: None,
        })
    }

    fn describe(&self, port: &NativePort) -> io::Result<Descriptor> {
        let lease = port
            .lease
            .as_ref()
            .ok_or_else(|| super::blocked("firmware HID lease retired"))?;
        LeaseSource::describe(self, &lease.handle)
    }
}

#[cfg(test)]
#[test]
fn native_functional_discovery_links() {
    use super::super::{Authorize, Limit, ReadAdmission, functional::discover};
    // Retain the Windows composition in the test image without polling it.
    fn link(authorize: Authorize<'_, ReadAdmission>, admission: ReadAdmission, limit: Limit<'_>) {
        drop(discover(&WindowsMetadata, authorize, admission, limit));
    }
    std::hint::black_box(link as fn(Authorize<'_, ReadAdmission>, ReadAdmission, Limit<'_>));
}
