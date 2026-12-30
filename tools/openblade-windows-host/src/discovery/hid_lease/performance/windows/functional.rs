//! The Windows source of functional discovery (`super::super::functional`).
//! It shares the process pool and the retirement of every firmware lease.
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
