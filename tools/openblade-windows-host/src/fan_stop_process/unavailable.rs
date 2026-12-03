//! The owner role's host while no Windows host is composed into this build:
//! uninhabited, so the shell refuses before acquisition (after the
//! session-zero check and the owner exclusion) and records that refusal.
//! Slice 5c-2's Windows host replaces it in the binary.

use super::handles::Handles;
use super::owner::NO_HOST;
use crate::fan_stop_owner::{
    Clock, Failure, Host, OpenRefused, PowerQueryFailed, Returning, Safety, SafetyBinding,
};
use core::time::Duration;
use openblade_domain::fan_stop::admission::SourceError;
use openblade_domain::fan_stop::admission::capture::{
    ControllerSource, SessionSource, SmbiosSource,
};
use openblade_domain::fan_stop::admission::driver::{DriverSource, HeldDriver};
use openblade_domain::fan_stop::admission::hid::HidSource;
use openblade_domain::fan_stop::admission::host::HostSource;
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::journal::{Files, PortResult};
use openblade_domain::fan_stop::mailbox::{
    BytePort, Mailbox, MailboxField, Options, PortRaised, Release,
};
use openblade_domain::fan_stop::reservation::OperationId;
use openblade_domain::fan_stop::sampler::SafetySnapshot;
use openblade_domain::fan_stop::{EndReason, FanStopSettings};
use std::io;

/// No Windows host and no clock: neither can be made.
#[derive(Clone, Copy, Debug)]
pub enum Unavailable {}

/// [`super::owner::Owner::execute`]'s factory for this build. Slice
/// 5c-2's `WindowsHost::new` takes `handles` into its `Shell` and returns
/// the host with the `MonotonicClock` it shares.
pub fn make(handles: Handles) -> Result<(Unavailable, Unavailable), Failure> {
    // The composed host moves each of them into its shell.
    let Handles {
        stop_requested,
        ownership_still_delegated,
        original_service_running,
    } = handles;
    drop((
        stop_requested,
        ownership_still_delegated,
        original_service_running,
    ));
    Err(Failure::new("InvalidOperationException", NO_HOST))
}

impl Clock for Unavailable {
    fn now(&self) -> i64 {
        match *self {}
    }
    fn wait(&self, _: Duration) {
        match *self {}
    }
}

impl HeldDriver for Unavailable {
    fn is_held(&self) -> bool {
        match *self {}
    }
    fn path(&self) -> &str {
        match *self {}
    }
    fn bytes(&self) -> Result<u64, SourceError> {
        match *self {}
    }
}

impl BytePort for Unavailable {
    fn select(&mut self, _: MailboxField, _: Duration) -> Result<PortResult, PortRaised> {
        match *self {}
    }
    fn read(&mut self, _: Duration) -> Result<PortResult, PortRaised> {
        match *self {}
    }
    fn write(&mut self, _: u8, _: Duration) -> Result<PortResult, PortRaised> {
        match *self {}
    }
    fn release(self) -> Release {
        match self {}
    }
}

impl Files for Unavailable {
    fn create_new(&self, _: &[u8]) -> io::Result<()> {
        match *self {}
    }
    fn append(&self, _: &[u8]) -> io::Result<()> {
        match *self {}
    }
    fn read(&self, _: usize) -> io::Result<Vec<u8>> {
        match *self {}
    }
}

impl Safety for Unavailable {
    fn wait_initial(&mut self) -> SafetySnapshot {
        match *self {}
    }
    fn begin_owned_stop(&mut self) -> SafetySnapshot {
        match *self {}
    }
    fn read_fresh(&mut self) -> SafetySnapshot {
        match *self {}
    }
    fn current(&self) -> SafetySnapshot {
        match *self {}
    }
    fn end(&mut self, _: EndReason, _: &str) {
        match *self {}
    }
    fn stop(&mut self) {
        match *self {}
    }
}

impl Host for Unavailable {
    type Pin = Self;
    type Port = Self;
    type Files = Self;
    type Safety = Self;

    fn process_windows(&self) -> bool {
        match *self {}
    }
    fn process_x64(&self) -> bool {
        match *self {}
    }
    fn host_source(&self) -> &dyn HostSource {
        match *self {}
    }
    fn smbios_source(&self) -> &dyn SmbiosSource {
        match *self {}
    }
    fn hid_source(&self) -> &dyn HidSource {
        match *self {}
    }
    fn session_source(&self) -> &dyn SessionSource {
        match *self {}
    }
    fn driver_source(&self) -> &dyn DriverSource {
        match *self {}
    }
    fn controller_source(&self) -> &dyn ControllerSource {
        match *self {}
    }
    fn system_session(&self) -> bool {
        match *self {}
    }
    fn ownership_still_delegated(&mut self) -> bool {
        match *self {}
    }
    fn original_service_running(&mut self) -> bool {
        match *self {}
    }
    fn new_guid(&mut self) -> OperationId {
        match *self {}
    }
    fn stop_requested(&self) -> bool {
        match *self {}
    }
    fn developer_attempt_refusal(&mut self) -> Option<String> {
        match *self {}
    }
    fn pin_driver(&mut self, _: &str, _: Option<&str>) -> Result<Self, String> {
        match *self {}
    }
    fn open_mailbox(
        &mut self,
        _: &Self,
        _: &'static Contract,
        _: Options,
    ) -> Result<Mailbox<Self>, OpenRefused> {
        match *self {}
    }
    fn query_adapter_power(&mut self, _: &'static Contract) -> Result<i32, PowerQueryFailed> {
        match *self {}
    }
    fn journal_files(&mut self) -> Self {
        match *self {}
    }
    fn start_safety(&mut self, _: FanStopSettings, _: SafetyBinding) -> Result<Self, String> {
        match *self {}
    }
    fn returning_to_automatic(&mut self, _: &Returning) {
        match *self {}
    }
}
