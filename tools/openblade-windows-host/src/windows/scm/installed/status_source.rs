use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{Builder, JoinHandle},
    time::Duration,
};

use tokio::{
    sync::watch,
    time::{Instant, sleep, timeout_at},
};

use super::{
    Caller, Observation, Pending, Snapshot, StatusSource,
    subscription::{Publication, REFRESH_INTERVAL},
};
use crate::service_frame::invalid;
#[cfg(feature = "service-hyperboost-v1")]
use crate::service_status::HyperBoostStatus;
use crate::service_status::observation::HostPresentation;

#[cfg(any(test, feature = "service-hardware-compile-check"))]
use super::FirmwareSource;

const REFRESH_BUDGET: Duration = Duration::from_secs(1);
/// How long a status keeps showing the last observed host while refreshes
/// bring no evidence. Managed keeps its published status for as long as an
/// observation is late; the one observation fact it bounds is Windows AC
/// presence (`ExternalPresenceFreshness`), whose window this is.
const HOST_RETENTION: Duration = Duration::from_secs(30);
const CONTROLLER_UNKNOWN: &str = "Competing controller observation is unavailable.";

enum DeviceMetadata {
    Unsupported,
    Unavailable,
    MatchedHost {
        model: String,
        hid: HidMetadata,
        // The registry's BIOS version, for `firmwareCompatibility` only.
        bios: Option<String>,
    },
}

enum HidMetadata {
    NoCandidate,
    Candidate,
    Ambiguous,
    Unavailable,
}

/// Whether this model has no reviewed usage pair (`discovery::hid_lease`'s
/// `functional`), so several HID collections are ordinary on it. Two laptops
/// that share a number share this too.
fn is_probed(model: &str) -> bool {
    use openblade_domain::model::{ALL, ControlCollection};
    ALL.iter()
        .any(|row| row.model == model && row.control == ControlCollection::FunctionalProbe)
}

/// Whether managed's production factory would publish reviewed Fan Stop
/// evidence for this host: only the exact model it admits
/// (`FAN_STOP_EVIDENCE_MODEL`), whatever its HID metadata says.
fn has_fan_stop_evidence(device: Option<&DeviceMetadata>) -> bool {
    matches!(
        device,
        Some(DeviceMetadata::MatchedHost { model, .. })
            if model == crate::service_status::FAN_STOP_EVIDENCE_MODEL
    )
}

/// Managed `FirmwareCompatibility` for the observed host
/// (`observation::firmware_compatibility`).
fn firmware_compatibility(device: Option<&DeviceMetadata>) -> u8 {
    let (model, bios) = match device {
        Some(DeviceMetadata::MatchedHost { model, bios, .. }) => {
            (Some(model.as_str()), bios.as_deref())
        }
        _ => (None, None),
    };
    crate::service_status::observation::firmware_compatibility(model, bios)
}

/// What a status shows about the observed host, or about none.
fn host_presentation(device: Option<&DeviceMetadata>) -> HostPresentation {
    let message = match device {
        Some(DeviceMetadata::Unsupported) => {
            "No verified supported device is available.".to_owned()
        }
        Some(DeviceMetadata::MatchedHost { model, hid, .. }) => {
            let detail = match hid {
                HidMetadata::NoCandidate => "no matching control HID metadata",
                HidMetadata::Candidate => "matching control HID metadata",
                HidMetadata::Ambiguous if is_probed(model) => {
                    "several HID collections, as this model has"
                }
                HidMetadata::Ambiguous => "ambiguous control HID metadata",
                HidMetadata::Unavailable => "control HID metadata unavailable",
            };
            if cfg!(feature = "service-mailbox-observation-v1") {
                format!(
                    "Matched {model} host ({detail}). Request a thermal observation to read its settings. Native controls remain unavailable."
                )
            } else {
                format!(
                    "Matched {model} host ({detail}). Firmware observation denied: adapter, activity and managed drain admission are unavailable."
                )
            }
        }
        Some(DeviceMetadata::Unavailable) | None => {
            if cfg!(feature = "service-mailbox-observation-v1") {
                "Device identity is unavailable. No fresh thermal observation is confirmed."
                    .to_owned()
            } else {
                "Device identity is unavailable. Firmware observation denied: adapter, activity and managed drain admission are unavailable.".to_owned()
            }
        }
    };
    HostPresentation::new(message, firmware_compatibility(device))
}

/// Managed `displayBrightnessHidAvailability` for the observed host
/// (`thermal_mutation::brightness_availability`): an identified host's model,
/// or none for an unsupported laptop, and nothing while identity is
/// unavailable.
#[cfg(feature = "service-brightness-hid-usage-v1")]
fn brightness_status(
    device: Option<&DeviceMetadata>,
    lane: Option<&super::thermal_mutation::brightness_hid::Lane>,
) -> u8 {
    let model = match device {
        Some(DeviceMetadata::MatchedHost { model, .. }) => Some(Some(model.as_str())),
        Some(DeviceMetadata::Unsupported) => Some(None),
        Some(DeviceMetadata::Unavailable) | None => None,
    };
    super::thermal_mutation::brightness_availability(model, lane)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Power {
    Battery,
    ExternalUnknown,
    Unknown,
}

impl Evidence {
    /// The presence probe's finding (`device_verification`): the matched
    /// host with one candidate control HID, or with several on a laptop whose
    /// control collection only its answers tell apart. It enumerates only; managed's
    /// `TryGetVerifiedDevice` also opens and verifies the device, and every
    /// native write takes its own fresh exact-device admission.
    fn present(&self) -> bool {
        match &self.device {
            DeviceMetadata::MatchedHost { model, hid, .. } => match hid {
                HidMetadata::Candidate => true,
                HidMetadata::Ambiguous => is_probed(model),
                HidMetadata::NoCandidate | HidMetadata::Unavailable => false,
            },
            DeviceMetadata::Unsupported | DeviceMetadata::Unavailable => false,
        }
    }
}

struct Evidence {
    device: DeviceMetadata,
    power: Power,
    controllers: Vec<String>,
    controller_warning: Option<&'static str>,
    /// Managed's HyperBoost status members, read with this evidence
    /// (`observe_hyperboost`).
    #[cfg(feature = "service-hyperboost-v1")]
    hyperboost: HyperBoostStatus,
}

/// What a refresh itself established, or the unknown state when it brought no
/// evidence. The status is built from the current refresh's, and every
/// decision inside the Service reads that one, so a missed refresh clears
/// them; only the pending HyperBoost restore, which only blocks, stays. The
/// last completed refresh's are shown to clients for a while
/// (`ConfirmedHost`, `Snapshot::with_retained_observation`).
#[derive(PartialEq, Eq)]
struct AdmissionFields {
    on_battery: bool,
    // Windows reports AC online (managed `HasFreshExternalPowerPresence`):
    // the only presence evidence a source classified as external has.
    external_power_present: bool,
    unsupported_laptop: bool,
    // The host matched the model with reviewed Fan Stop evidence.
    fan_stop_evidence: bool,
    // The guardian reservation read at start was not Clear.
    #[cfg(feature = "service-fan-stop-v1")]
    fan_stop_recovery: bool,
    controllers: Vec<String>,
    controller_warning: Option<&'static str>,
    #[cfg(feature = "service-hyperboost-v1")]
    hyperboost: HyperBoostStatus,
    #[cfg(feature = "service-brightness-hid-usage-v1")]
    display_brightness_hid: u8,
}

/// The fields of a completed refresh, kept to show clients. Not an
/// `AdmissionFields`, so that nothing decides from it.
#[derive(Clone, PartialEq, Eq)]
struct ShownFields(Arc<AdmissionFields>);

/// What the last refresh that brought evidence showed.
struct ConfirmedHost {
    presentation: HostPresentation,
    fields: ShownFields,
    at: Instant,
    /// The lifecycle epoch that refresh started in.
    epoch: u64,
    /// A later refresh brought no evidence, so the status retains it.
    retained: bool,
}

impl ConfirmedHost {
    /// Whether it may still be shown without new evidence: within
    /// `HOST_RETENTION`, and in the epoch it was observed in. A session or
    /// power notice changes the epoch and low power has none.
    fn stands(&self, epoch: Option<u64>) -> bool {
        epoch == Some(self.epoch) && self.at.elapsed() <= HOST_RETENTION
    }
}

/// The last publication, without its revision a comparison of what it says.
struct Published {
    revision: i64,
    /// The current refresh's.
    fields: Arc<AdmissionFields>,
    /// The confirmed ones a missed refresh shows clients.
    retained: Option<ShownFields>,
    host: HostPresentation,
}

type ReadEvidence = dyn Fn(&AtomicBool) -> Evidence + Send + Sync;

struct Refresh {
    cancel: Arc<AtomicBool>,
    worker: JoinHandle<Option<Evidence>>,
}

impl Refresh {
    async fn wait(&self) {
        while !self.worker.is_finished() {
            sleep(Duration::from_millis(5)).await;
        }
    }

    fn finish(self) -> io::Result<Option<Evidence>> {
        self.worker
            .join()
            .map_err(|_| io::Error::other("status observer panicked"))
    }
}

struct ObservedStatus {
    read: Option<Arc<ReadEvidence>>,
    #[cfg(any(test, feature = "service-hardware-compile-check"))]
    firmware: Option<FirmwareSource>,
    refresh: Option<Refresh>,
    last: Option<Published>,
    /// The origin whose lifecycle epoch bounds a retained host; without one
    /// nothing is retained.
    origin: Option<Arc<dyn StatusOrigin>>,
    /// The epoch the last started refresh began in.
    refresh_epoch: Option<u64>,
    host: Option<ConfirmedHost>,
    observed_at: Option<Instant>,
    publisher: Option<watch::Sender<Arc<Publication>>>,
    metadata: Option<Arc<Publication>>,
    /// The display-brightness lane whose last resolution is published as
    /// managed `displayBrightnessHidAvailability` (`brightness_status`).
    #[cfg(feature = "service-brightness-hid-usage-v1")]
    brightness: Option<Arc<super::thermal_mutation::brightness_hid::Lane>>,
    /// The guardian reservation read at start, shared with the mailbox
    /// reader (`fan_stop_startup`).
    #[cfg(feature = "service-fan-stop-v1")]
    fan_stop_startup: super::fan_stop_startup::Startup,
    /// The read source each metadata outcome reports to as a presence probe
    /// (`MailboxSource::probed`).
    #[cfg(feature = "service-mailbox-observation-v1")]
    probe: Option<super::mailbox_read::MailboxSource>,
}

impl ObservedStatus {
    fn new(read: impl Fn(&AtomicBool) -> Evidence + Send + Sync + 'static) -> Self {
        Self {
            read: Some(Arc::new(read)),
            #[cfg(any(test, feature = "service-hardware-compile-check"))]
            firmware: None,
            refresh: None,
            last: None,
            origin: None,
            refresh_epoch: None,
            host: None,
            observed_at: None,
            publisher: None,
            metadata: None,
            #[cfg(feature = "service-brightness-hid-usage-v1")]
            brightness: None,
            #[cfg(feature = "service-fan-stop-v1")]
            fan_stop_startup: Default::default(),
            #[cfg(feature = "service-mailbox-observation-v1")]
            probe: None,
        }
    }

    fn epoch(&self) -> Option<u64> {
        self.origin.as_ref()?.power_epoch()
    }

    async fn refresh(&mut self) -> io::Result<Option<Evidence>> {
        let read = self
            .read
            .as_ref()
            .ok_or_else(|| invalid("status source retired"))?;
        if let Some(prior) = self.refresh.take() {
            // A timed-out or canceled request keeps ownership of its worker.
            // Never queue a replacement behind a still-running observation.
            if !prior.worker.is_finished() {
                self.refresh = Some(prior);
                return Ok(None);
            }
            prior.finish()?;
        }
        self.refresh_epoch = self.epoch();
        let deadline = Instant::now() + REFRESH_BUDGET;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let read = read.clone();
        // Synchronous OS calls can stall. Keep them off the SCM Tokio runtime
        // so an unconfirmed drain cannot block runtime teardown. An unfinished
        // thread is only released on failed retirement/process exit.
        let worker = Builder::new()
            .name("openblade-status-observer".to_owned())
            .spawn(move || {
                (!worker_cancel.load(Ordering::Relaxed)).then(|| read(&worker_cancel))
            })?;
        let refresh = self.refresh.insert(Refresh { cancel, worker });
        if timeout_at(deadline, refresh.wait()).await.is_err() {
            refresh.cancel.store(true, Ordering::Relaxed);
            return Ok(None);
        }
        let fresh = Instant::now() < deadline;
        let evidence = self.refresh.take().expect("completed refresh").finish()?;
        Ok(evidence.filter(|_| fresh))
    }

    async fn observe_since(&mut self, requested: Instant) -> io::Result<()> {
        if self.read.is_none() {
            return Err(invalid("status source retired"));
        }
        if self
            .observed_at
            .is_some_and(|observed| observed > requested)
        {
            return Ok(());
        }
        let observed = async {
            let evidence = self.refresh().await?;
            self.publish(evidence)?;
            self.observed_at = Some(Instant::now());
            Ok(())
        }
        .await;
        if observed.is_err() {
            self.close();
        }
        observed
    }

    /// One Windows power observation outside `observe_since`, as the
    /// lifecycle power-source pass and the temporary-charge source event make
    /// it: the observed power and whether its publication changed, or `None`
    /// when the refresh yields no evidence. A failure closes the feed as
    /// `observe_since` does.
    async fn observe_power(&mut self) -> io::Result<Option<(Power, bool)>> {
        let observed = async {
            let Some(evidence) = self.refresh().await? else {
                return Ok(None);
            };
            let power = evidence.power;
            Ok(Some((power, self.publish(Some(evidence))?)))
        }
        .await;
        if observed.is_err() {
            self.close();
        }
        observed
    }

    /// A fatal observer failure closes the feed before any other connection
    /// can reuse its last successful publication.
    fn close(&mut self) {
        self.read = None;
        self.observed_at = None;
        self.publisher = None;
    }

    /// Confirms the host a completed refresh `presented` beside its `fields`,
    /// or retains the confirmed one while it stands: the presentation to
    /// show, and the fields to show clients in place of the unknown ones. It
    /// changes what is shown only.
    fn present_host(
        &mut self,
        presented: Option<HostPresentation>,
        fields: &Arc<AdmissionFields>,
    ) -> (HostPresentation, Option<ShownFields>) {
        if let Some(presentation) = presented {
            self.host = self.refresh_epoch.map(|epoch| ConfirmedHost {
                presentation: presentation.clone(),
                fields: ShownFields(fields.clone()),
                at: Instant::now(),
                epoch,
                retained: false,
            });
            return (presentation, None);
        }
        let epoch = self.epoch();
        self.host = self.host.take().filter(|host| host.stands(epoch));
        match &mut self.host {
            Some(host) => {
                host.retained = true;
                (host.presentation.clone(), Some(host.fields.clone()))
            }
            None => (host_presentation(None), None),
        }
    }

    /// Ends a retained host that no longer stands; true when it published the
    /// unknown one. The origin tick asks, so a lifecycle
    /// boundary does not wait for the next refresh.
    fn end_retained_host(&mut self) -> io::Result<bool> {
        let epoch = self.epoch();
        let ended = self.publisher.is_some()
            && self
                .host
                .as_ref()
                .is_some_and(|host| host.retained && !host.stands(epoch));
        // The last refresh brought no evidence, so nothing else changes.
        if ended { self.publish(None) } else { Ok(false) }
    }

    /// Publishes the observed metadata; false when it repeats the last one.
    /// Each completed enumeration is one presence probe. A refresh that
    /// brought back none (a stalled or still-running observer, which also
    /// covers power, process inventory and HyperBoost) is no probe, as
    /// managed's blocked probe delays its observation without failing it.
    fn publish(&mut self, evidence: Option<Evidence>) -> io::Result<bool> {
        #[cfg(feature = "service-mailbox-observation-v1")]
        if let (Some(probe), Some(evidence)) = (&self.probe, &evidence) {
            probe.probed(evidence.present());
        }
        let presented = evidence
            .as_ref()
            .map(|current| host_presentation(Some(&current.device)));
        let unsupported_laptop = matches!(
            evidence.as_ref().map(|current| &current.device),
            Some(DeviceMetadata::Unsupported)
        );
        let fan_stop_evidence =
            has_fan_stop_evidence(evidence.as_ref().map(|current| &current.device));
        // The guardian controller's projection reads the evidence from the
        // handle it shares with this status (`current_policy`).
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        self.fan_stop_startup.set_evident(fan_stop_evidence);
        // The pending restore the last status reported stands until a
        // journal read establishes another (`HyperBoostStatus::resolved`).
        // Nothing observed establishes none of the members and keeps it,
        // or keeps none: an unreadable journal after that is still the
        // first answer.
        #[cfg(feature = "service-hyperboost-v1")]
        let hyperboost = {
            let prior = self
                .last
                .as_ref()
                .map_or(HyperBoostStatus::UNOBSERVED, |last| {
                    last.fields.hyperboost.clone()
                });
            match evidence.as_ref() {
                Some(current) => current.hyperboost.clone().resolved(&prior),
                None => HyperBoostStatus {
                    restore_pending: prior.restore_pending,
                    journal_blocked: prior.journal_blocked,
                    ..HyperBoostStatus::UNOBSERVED
                },
            }
        };
        #[cfg(feature = "service-brightness-hid-usage-v1")]
        let display_brightness_hid = brightness_status(
            evidence.as_ref().map(|current| &current.device),
            self.brightness.as_deref(),
        );
        let (power, controllers, controller_warning) = evidence.map_or(
            (Power::Unknown, vec![], Some(CONTROLLER_UNKNOWN)),
            |current| {
                (
                    current.power,
                    current.controllers,
                    current.controller_warning,
                )
            },
        );
        let fields = Arc::new(AdmissionFields {
            on_battery: power == Power::Battery,
            external_power_present: power == Power::ExternalUnknown,
            unsupported_laptop,
            fan_stop_evidence,
            #[cfg(feature = "service-fan-stop-v1")]
            fan_stop_recovery: self.fan_stop_startup.fenced(),
            controllers,
            controller_warning,
            #[cfg(feature = "service-hyperboost-v1")]
            hyperboost,
            #[cfg(feature = "service-brightness-hid-usage-v1")]
            display_brightness_hid,
        });
        let (host, retained) = self.present_host(presented, &fields);
        // Keep one revision across caller projections. Evidence the status
        // does not show creates no new revision. Windows AC presence is shown
        // (`writesBlocked`, `with_external_power_presence`), so unknown
        // versus unclassified external power is a new revision.
        let revision = match &self.last {
            Some(last)
                if last.fields == fields && last.retained == retained && last.host == host =>
            {
                return Ok(false);
            }
            Some(last) => last
                .revision
                .max(
                    self.publisher
                        .as_ref()
                        .map_or(0, |p| p.borrow().active.revision()),
                )
                .checked_add(1)
                .ok_or_else(|| invalid("status revision exhausted"))?,
            None => 0,
        };
        let project = |fields: &AdmissionFields, access, message| {
            let status = Snapshot::observed_read_only(
                revision,
                access,
                fields.on_battery,
                fields.unsupported_laptop,
                fields.controllers.clone(),
                fields.controller_warning,
                message,
            )
            .with_fan_stop_evidence(fields.fan_stop_evidence)
            .with_host_presentation(&host)
            .with_external_power_presence(fields.external_power_present);
            #[cfg(feature = "service-fan-stop-v1")]
            let status = status.with_fan_stop_recovery(fields.fan_stop_recovery);
            #[cfg(feature = "service-hyperboost-v1")]
            let status = status.with_hyperboost(&fields.hyperboost);
            #[cfg(feature = "service-brightness-hid-usage-v1")]
            let status = status.with_display_brightness_hid(fields.display_brightness_hid);
            status
        };
        // The current refresh's status, showing clients the retained fields
        // projected the same way.
        let view = |access, message: &str| {
            let status = project(&fields, access, message.to_owned());
            match &retained {
                Some(ShownFields(retained)) => status.with_retained_observation(
                    project(retained, access, message.to_owned()),
                    retained.fan_stop_evidence,
                ),
                None => status,
            }
        };
        let publication = Arc::new(Publication {
            active: view(0, ""),
            inactive: view(
                1,
                "Another Windows session currently controls OpenBlade hardware.",
            ),
        });
        self.metadata = Some(publication.clone());
        if let Some(publisher) = &self.publisher {
            publisher.send_replace(publication);
        } else {
            self.publisher = Some(watch::Sender::new(publication));
        }
        self.last = Some(Published {
            revision,
            fields,
            retained,
            host,
        });
        Ok(true)
    }
}

impl StatusSource for ObservedStatus {
    fn snapshot(&mut self, caller: Caller, requested: Instant) -> Pending<'_, Snapshot> {
        Box::pin(async move {
            let access = caller.access()?;
            self.observe_since(requested).await?;
            let publication = self.publisher.as_ref().expect("observed status").borrow();
            Ok(if access == 0 {
                publication.active.clone()
            } else {
                publication.inactive.clone()
            })
        })
    }

    fn observe_performance(&mut self, caller: Caller, deadline: Instant) -> Observation {
        #[cfg(not(any(test, feature = "service-hardware-compile-check")))]
        {
            let _ = (caller, deadline);
            Box::pin(async { Ok(None) })
        }
        #[cfg(any(test, feature = "service-hardware-compile-check"))]
        self.firmware.as_ref().map_or_else(
            || Box::pin(async { Ok(None) }) as Observation,
            |firmware| firmware.observe(caller, deadline),
        )
    }

    fn publications(&self) -> Option<watch::Receiver<Arc<Publication>>> {
        self.publisher.as_ref().map(watch::Sender::subscribe)
    }

    fn refresh_publications(&mut self) -> Pending<'_, Instant> {
        Box::pin(async {
            if self.read.is_none() {
                return Err(invalid("status source retired"));
            }
            if let Some(due) = self.observed_at.map(|observed| observed + REFRESH_INTERVAL)
                && Instant::now() < due
            {
                return Ok(due);
            }
            self.observe_since(Instant::now()).await?;
            Ok(self.observed_at.expect("observed status") + REFRESH_INTERVAL)
        })
    }

    fn drain(&mut self) -> Pending<'_, ()> {
        self.drain_by(Instant::now() + super::SOURCE_DRAIN_TIMEOUT)
    }
    fn drain_by(&mut self, deadline: Instant) -> Pending<'_, ()> {
        Box::pin(async move {
            self.begin_drain();
            let (observer, firmware) =
                tokio::join!(retire_observer(&mut self.refresh, deadline), async {
                    #[cfg(any(test, feature = "service-hardware-compile-check"))]
                    if let Some(firmware) = &self.firmware {
                        firmware.stop().await?;
                    }
                    Ok(())
                });
            observer.and(firmware)
        })
    }
}

impl ObservedStatus {
    /// The first step of a drain: nothing is published or observed again,
    /// and a running observation is told to stop. It waits for nothing.
    fn begin_drain(&mut self) {
        self.read = None;
        self.last = None;
        self.host = None;
        self.observed_at = None;
        self.publisher = None;
        if let Some(refresh) = &self.refresh {
            refresh.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// The reply of a drain whose observer was still running at its deadline.
const OBSERVER_RUNNING: &str = "The status observer did not stop before the drain deadline.";

/// Waits for the observation `begin_drain` cancelled to return, until
/// `deadline` at most.
///
/// The observer runs synchronous OS calls on its own thread and holds no
/// device handle, gate or journal, so nothing a drain does next depends on
/// it. A call that never returns is therefore reported, not waited for: the
/// drain fails, as an unconfirmed retirement always has, and the thread is
/// released with the process.
async fn retire_observer(refresh: &mut Option<Refresh>, deadline: Instant) -> io::Result<()> {
    let Some(running) = refresh.as_ref() else {
        return Ok(());
    };
    if timeout_at(deadline, running.wait()).await.is_err() {
        return Err(io::Error::new(io::ErrorKind::TimedOut, OBSERVER_RUNNING));
    }
    refresh
        .take()
        .map_or(Ok(()), |retired| retired.finish().map(drop))
}

impl Drop for ObservedStatus {
    fn drop(&mut self) {
        if let Some(refresh) = &self.refresh {
            refresh.cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(not(test))]
#[path = "../lifecycle.rs"]
#[allow(dead_code)]
mod lifecycle;

#[cfg(not(test))]
pub(super) fn native_status_source(
    origin: Arc<crate::loaded_origin::Origin>,
) -> io::Result<Box<dyn StatusSource>> {
    #[cfg(feature = "service-mailbox-observation-v1")]
    let mailbox = super::mailbox_read::MailboxSource::acquire(origin.clone())?;
    #[cfg(feature = "service-thermal-mutation-v1")]
    return Ok(Box::new({
        let runtime = super::thermal_mutation::Runtime::native(origin.clone(), &mailbox);
        let mut inner = ObservedStatus::new(read_windows);
        inner.probe = Some(mailbox.clone());
        // The observer publishes the requests' own lane's resolution.
        #[cfg(feature = "service-brightness-hid-usage-v1")]
        {
            inner.brightness = runtime.brightness_lane();
        }
        // Managed's guardian client inspects its store once, as it is
        // constructed; the status and every writer share what it read.
        #[cfg(feature = "service-fan-stop-v1")]
        {
            inner.fan_stop_startup = mailbox.fan_stop_startup();
            inner.fan_stop_startup.load_windows();
        }
        // The guardian controller over managed's Windows client
        // (`WindowsFanStopGuardianClient`), with the startup disposition read
        // above. The guardian is the image this Service's own epoch holds. The
        // client reports it unavailable, and starts nothing, when the epoch
        // has none or its installation checks fail; its availability reads
        // the reviewed contract and running EC firmware from the host's
        // registry and SMBIOS, opening no device.
        // The pump's input is the continuity the maintenance pass publishes.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        {
            use openblade_platform_windows::fan_stop_admission::{
                PROCESS_X64, WindowsAdmissionReaders,
            };
            use openblade_windows_host::fan_stop_client::{self, Continuation};
            let lifetime = origin.clone();
            let continuity = Arc::new(super::thermal_mutation::FanStopContinuity::new(move || {
                lifetime.verify().is_err() || lifetime.lifecycle.low_power_or_unknown()
            }));
            let pump = continuity.clone();
            let client = fan_stop_client::windows::installed(
                origin.guardian_image()?,
                inner.fan_stop_startup.disposition(),
                || {
                    super::thermal_mutation::fan_stop_availability(
                        PROCESS_X64,
                        &WindowsAdmissionReaders,
                        &WindowsAdmissionReaders,
                    )
                },
                move || pump.admission(),
            );
            runtime.compose_fan_stop(
                Arc::from(client),
                &mailbox,
                continuity,
                super::thermal_mutation::new_fan_stop_operation,
            );
        }
        inner.origin = Some(origin.clone());
        // A thread that cannot start leaves the pad's operations answered as
        // unavailable. Nothing is opened before one needs the pad.
        #[cfg(feature = "service-cooling-pad-v1")]
        if let Ok(pad) = super::cooling_pad::Pad::native(origin.clone(), runtime.mirror_tap()) {
            runtime.compose_cooling_pad(pad, &mailbox);
        }
        GuardedStatus {
            inner,
            power_epoch: None,
            mutation: Some(runtime),
            #[cfg(any(
                feature = "service-lifecycle-shutdown-v1",
                feature = "service-session-power-relay-v1"
            ))]
            lifecycle: super::session_lifecycle::Ports::native(&origin),
            origin,
            mailbox,
        }
    }));
    #[cfg(not(feature = "service-thermal-mutation-v1"))]
    Ok(compose_guarded_status(
        ObservedStatus::new(read_windows),
        origin,
        #[cfg(feature = "service-mailbox-observation-v1")]
        mailbox,
    ))
}
#[cfg(any(test, not(feature = "service-thermal-mutation-v1")))]
fn compose_guarded_status(
    inner: ObservedStatus,
    origin: Arc<dyn StatusOrigin>,
    #[cfg(feature = "service-mailbox-observation-v1")] mailbox: super::mailbox_read::MailboxSource,
) -> Box<dyn StatusSource> {
    let mut inner = inner;
    inner.origin = Some(origin.clone());
    #[cfg(feature = "service-mailbox-observation-v1")]
    {
        inner.probe = Some(mailbox.clone());
    }
    Box::new(GuardedStatus {
        inner,
        origin,
        power_epoch: None,
        #[cfg(feature = "service-thermal-mutation-v1")]
        mutation: None,
        #[cfg(any(
            feature = "service-lifecycle-shutdown-v1",
            feature = "service-session-power-relay-v1"
        ))]
        lifecycle: Default::default(),
        #[cfg(feature = "service-mailbox-observation-v1")]
        mailbox,
    })
}

pub(super) trait StatusOrigin: Send + Sync {
    // The lifecycle epoch: `process_power_source` observes Windows power once
    // per epoch, and the temporary-charge source events coalesce by it.
    fn power_epoch(&self) -> Option<u64> {
        None
    }
    fn verify(&self) -> io::Result<()>;
    fn revoke(&self);
    fn normal_stop(&self) {
        self.revoke();
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn admit_owned_stop(&self) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn low_power_wake(&self) -> Option<Arc<tokio::sync::Notify>> {
        None
    }
    // Only the metadata-only composition drains through the origin; the mailbox reader drains otherwise.
    #[cfg_attr(feature = "service-mailbox-observation-v1", allow(dead_code))]
    fn confirm_metadata_drain(&self) -> io::Result<()>;
    /// Tells every record of the Stop that begins when it must be in place.
    fn end_records_by(&self, end: std::time::Instant);
    fn confirm_transport_drain(&self) -> io::Result<()>;
}
impl StatusOrigin for crate::loaded_origin::Origin {
    fn power_epoch(&self) -> Option<u64> {
        self.lifecycle.active()
    }
    fn normal_stop(&self) {
        self.revoke_for_stop()
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn admit_owned_stop(&self) -> io::Result<()> {
        self.verify_owned_stop()
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn low_power_wake(&self) -> Option<Arc<tokio::sync::Notify>> {
        Some(self.lifecycle.suspended())
    }
    fn verify(&self) -> io::Result<()> {
        self.verify()
    }
    fn revoke(&self) {
        self.revoke();
    }
    fn confirm_metadata_drain(&self) -> io::Result<()> {
        self.confirm_metadata_drain()
    }
    fn end_records_by(&self, end: std::time::Instant) {
        self.end_records_by(end);
    }
    fn confirm_transport_drain(&self) -> io::Result<()> {
        self.confirm_transport_drain()
    }
}
struct GuardedStatus {
    #[cfg(feature = "service-thermal-mutation-v1")]
    mutation: Option<super::thermal_mutation::Runtime>,
    inner: ObservedStatus,
    origin: Arc<dyn StatusOrigin>,
    /// The lifecycle epoch whose Windows power the published metadata last
    /// observed (`process_power_source`).
    power_epoch: Option<u64>,
    #[cfg(feature = "service-mailbox-observation-v1")]
    mailbox: super::mailbox_read::MailboxSource,
    /// The Tray's complete shutdown and the Session Agent's power relay.
    #[cfg(any(
        feature = "service-lifecycle-shutdown-v1",
        feature = "service-session-power-relay-v1"
    ))]
    lifecycle: super::session_lifecycle::Ports,
}
impl GuardedStatus {
    /// Managed classifies the new power source when its power-change handler
    /// starts, before the transition, and releasing a stale power-only write
    /// block publishes that source (`ChangePowerSourceCore`,
    /// `ReleasePowerOnlyWriteBlockForClassifiedSource`). Native holds no such
    /// block: each step reads 07/8C under its own fresh Windows power
    /// admission. The published source is what the two share. Status metadata
    /// otherwise follows Windows power only at the subscription refresh, so a
    /// lifecycle reconciliation on the same origin tick rebased the new
    /// destination on the previous source. Each lifecycle epoch (an SCM power,
    /// session or suspend notice) is therefore observed once, before the tick
    /// reconciles. `observed` says that the temporary-charge source event has
    /// already attempted this tick's observation. One attempt settles the
    /// epoch: a refresh that yields no evidence is not retried, because each
    /// attempt can hold the source lock for the refresh budget, and the 2 s
    /// subscription refresh publishes the source instead. The source admits
    /// no thermal write; the Agent's display automation and display-power
    /// admission act on it.
    async fn publish_power_source(&mut self, epoch: Option<u64>, observed: bool) -> io::Result<()> {
        if epoch.is_none() || epoch == self.power_epoch {
            return Ok(());
        }
        self.power_epoch = epoch;
        if observed {
            return Ok(());
        }
        self.origin.verify()?;
        #[cfg(feature = "service-mailbox-observation-v1")]
        let observed = Self::observe_power(&mut self.inner, &self.mailbox).await?;
        #[cfg(not(feature = "service-mailbox-observation-v1"))]
        let observed = self.inner.observe_power().await?;
        if observed.is_none() {
            return Ok(());
        }
        self.origin.verify()
    }
    /// Observes Windows power into `inner`'s status metadata. Unchanged
    /// metadata, as across a lock or a notice that keeps the Windows power
    /// kind, publishes nothing. Changed metadata is decorated as
    /// `refresh_publications` decorates its observation, before any await:
    /// the retained thermal state, the user's policy and the public facts
    /// over the new metadata, so no subscriber sees the raw metadata status.
    /// It takes the fields it uses, so a caller may hold the runtime.
    #[cfg(feature = "service-mailbox-observation-v1")]
    async fn observe_power(
        inner: &mut ObservedStatus,
        mailbox: &super::mailbox_read::MailboxSource,
    ) -> io::Result<Option<Power>> {
        let Some((power, changed)) = inner.observe_power().await? else {
            return Ok(None);
        };
        if changed {
            Self::decorate_metadata(inner, mailbox)?;
        }
        Ok(Some(power))
    }
    #[cfg(feature = "service-mailbox-observation-v1")]
    fn decorate_metadata(
        inner: &ObservedStatus,
        mailbox: &super::mailbox_read::MailboxSource,
    ) -> io::Result<()> {
        if let (Some(publisher), Some(metadata)) = (&inner.publisher, &inner.metadata) {
            mailbox.decorate(publisher, metadata.clone())?;
        }
        Ok(())
    }
    #[cfg(feature = "service-temporary-charge-v1")]
    fn publish_battery_update(
        &self,
        update: super::thermal_mutation::BatteryUpdate,
    ) -> io::Result<()> {
        if let Some(publisher) = &self.inner.publisher {
            let applied = update.apply(publisher.borrow().active.clone());
            let status = rebased_battery_status(publisher, &self.mailbox, applied)?;
            publisher.send_replace(Arc::new(Publication {
                inactive: status.inactive_mutation(),
                active: status,
            }));
        }
        Ok(())
    }
}
/// The status a battery result publishes: the update, already applied to the latest
/// publication, with the public facts as they are now
/// (`ReadSource::project_public`), the derived write block and the device
/// verification and special-key capability (`ReadSource::project_device`), at
/// the next revision. The battery request's reply and the lifecycle's battery
/// notices both publish through this one step, so neither can skip a
/// projection. It does not pass `project_beside_thermal`: the update carries
/// its own saved Battery family.
#[cfg(feature = "service-thermal-mutation-v1")]
fn rebased_battery_status(
    publisher: &watch::Sender<Arc<Publication>>,
    mailbox: &super::mailbox_read::MailboxSource,
    applied: Snapshot,
) -> io::Result<Snapshot> {
    let mut status = applied;
    if let super::mailbox_read::MailboxSource::Reader(reader) = mailbox {
        status = reader.project_public(status);
        #[cfg(feature = "service-thermal-mutation-v1")]
        {
            status = reader.derive_writes_blocked(status);
        }
        status = reader.project_device(status);
    }
    status.set_observation_revision(
        publisher
            .borrow()
            .active
            .revision()
            .checked_add(1)
            .ok_or_else(|| invalid("status revision exhausted"))?,
    );
    Ok(status)
}
/// How long a read no client asked for may take: the convergence loop's
/// periodic one (D5), and the one after the exit of a pad that left.
#[cfg(any(
    feature = "service-thermal-convergence-v1",
    all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
))]
const OBSERVE_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// Reads the device outside any ObserveState, so it requests no live reading.
/// As an ObserveState's read it is bounded by its deadline, and a failed or
/// late one is no reading, so the tick goes on carrying low-power and
/// lifecycle work. Only fatal admission evidence ends the Service.
#[cfg(any(
    feature = "service-thermal-convergence-v1",
    all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
))]
async fn observe_now(
    mailbox: &super::mailbox_read::MailboxSource,
    publisher: &watch::Sender<Arc<Publication>>,
) -> io::Result<()> {
    let deadline = Instant::now() + OBSERVE_BUDGET;
    let current = publisher.borrow().active.clone();
    let observe = mailbox.observe(current, deadline, publisher.clone());
    match timeout_at(deadline, observe).await {
        Ok(Err(error)) if super::thermal_mutation::is_fatal_admission(&error) => Err(error),
        _ => Ok(()),
    }
}

/// Publishes the status a reconciliation of saved intent returned, as a
/// performance request's is: rebased on the latest publication, projected
/// with this user's policy, retained by the Reader and given the next
/// revision.
/// A performance shortcut's status is published the same way.
#[cfg(any(
    feature = "service-fan-mutation-v2",
    feature = "service-profile-triggers-v1",
    feature = "service-fan-stop-v1",
    feature = "service-performance-shortcut-v1",
    feature = "service-hyperboost-v1",
    feature = "service-firmware-override-v1"
))]
fn publish_reconciled(
    publisher: &watch::Sender<Arc<Publication>>,
    mailbox: &super::mailbox_read::MailboxSource,
    status: Snapshot,
) -> io::Result<Snapshot> {
    let mut status = mailbox.rebase_mutation(&status, &publisher.borrow().active);
    if let super::mailbox_read::MailboxSource::Reader(reader) = mailbox {
        status = reader.current_policy(status)?;
        reader.retain_mutation(&status);
    }
    publish_next(publisher, status)
}
/// Publishes the latest status projected with the Reader's held shortcut
/// preview. A preview reads nothing, so the Reader retains nothing: its read
/// witness and retention window stay those of the last real read.
#[cfg(feature = "service-performance-shortcut-v1")]
fn publish_preview(
    publisher: &watch::Sender<Arc<Publication>>,
    reader: &super::mailbox_read::ReadSource,
) -> io::Result<Snapshot> {
    let latest = publisher.borrow().active.clone();
    publish_next(publisher, reader.current_policy(latest)?)
}
/// Publishes the latest status again with the ownership as it is now.
#[cfg(feature = "service-lighting-input-v1")]
fn republish_lighting(
    publisher: &watch::Sender<Arc<Publication>>,
    mailbox: &super::mailbox_read::MailboxSource,
    notice: Option<&str>,
) -> io::Result<()> {
    let latest = publisher.borrow().active.clone();
    let status = match mailbox {
        super::mailbox_read::MailboxSource::Reader(reader) => reader.current_policy(latest)?,
        _ => latest,
    };
    let status = match notice {
        Some(message) => status.with_lighting_policy_message(message),
        None => status,
    };
    publish_next(publisher, status).map(drop)
}

/// The lighting input's handle on the latest publication: its delegation view
/// and its republication when a failed frame ends the renderer (`Faulted`).
#[cfg(feature = "service-lighting-input-v1")]
fn lighting_input_handle(
    runtime: super::thermal_mutation::Runtime,
    mailbox: super::mailbox_read::MailboxSource,
    publisher: watch::Sender<Arc<Publication>>,
) -> std::rc::Rc<super::thermal_mutation::LightingInput> {
    let view = {
        let publisher = publisher.clone();
        Box::new(move || publisher.borrow().active.lighting_view())
    };
    let publish = {
        let mailbox = mailbox.clone();
        #[cfg(feature = "service-lighting-restore-v1")]
        let runtime = runtime.clone();
        Box::new(move || {
            #[cfg(feature = "service-lighting-restore-v1")]
            let notice = runtime.take_lighting_notice();
            #[cfg(not(feature = "service-lighting-restore-v1"))]
            let notice = None;
            republish_lighting(&publisher, &mailbox, notice)
        })
    };
    super::thermal_mutation::LightingInput::new(runtime, mailbox, view, publish)
}
/// Sends `status` with the revision after the latest publication's.
#[cfg(any(
    feature = "service-fan-mutation-v2",
    feature = "service-profile-triggers-v1",
    feature = "service-fan-stop-v1",
    feature = "service-performance-shortcut-v1",
    feature = "service-hyperboost-v1",
    feature = "service-lighting-v1",
    feature = "service-one-shot-laptop-controls-v1",
    feature = "service-firmware-override-v1"
))]
pub(super) fn publish_next(
    publisher: &watch::Sender<Arc<Publication>>,
    mut status: Snapshot,
) -> io::Result<Snapshot> {
    status.set_observation_revision(
        publisher
            .borrow()
            .active
            .revision()
            .checked_add(1)
            .ok_or_else(|| invalid("status revision exhausted"))?,
    );
    publisher.send_replace(Arc::new(Publication {
        inactive: status.inactive_mutation(),
        active: status.clone(),
    }));
    Ok(status)
}
/// Publishes the latest status, joined to what the one-shot reconciliation
/// read (`ReadSource::current_policy`), with a laptop-recovery `message`.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
fn publish_recovery(
    publisher: &watch::Sender<Arc<Publication>>,
    mailbox: &super::mailbox_read::MailboxSource,
    message: &str,
) -> io::Result<()> {
    let mut status = publisher.borrow().active.clone();
    if let super::mailbox_read::MailboxSource::Reader(reader) = mailbox {
        status = reader.current_policy(status)?;
    }
    publish_next(publisher, status.with_one_shot_message(message))?;
    Ok(())
}
impl StatusSource for GuardedStatus {
    // Every served request passes here with its caller's pair before it is
    // dispatched (`readiness::admit_user`).
    #[cfg(feature = "service-fan-stop-v1")]
    fn admit_user(&mut self, caller: Caller, sid: &str) {
        if let Some(runtime) = &self.mutation {
            runtime.admit_fan_stop_pair(&caller, sid);
        }
    }
    #[cfg(feature = "service-lifecycle-shutdown-v1")]
    fn shutdown(
        &self,
    ) -> Option<(
        std::rc::Rc<super::session_lifecycle::ShutdownSignal>,
        super::session_lifecycle::Quiesced,
    )> {
        let signal = self.lifecycle.shutdown.clone()?;
        // A composition without the runtime runs no operation to wait for.
        let quiesced: super::session_lifecycle::Quiesced = match &self.mutation {
            Some(runtime) => Box::pin(runtime.quiesced()),
            None => Box::pin(async {}),
        };
        Some((signal, quiesced))
    }
    #[cfg(feature = "service-session-power-relay-v1")]
    fn session_power_relay(&self) -> Option<std::rc::Rc<super::session_lifecycle::Relay>> {
        self.lifecycle.relay.clone()
    }
    #[cfg(all(
        feature = "service-diagnostics-export-v1",
        feature = "service-thermal-mutation-v1"
    ))]
    fn diagnostics(&self) -> crate::diagnostic_export::Sources {
        let mut sources = crate::diagnostic_export::Sources::service();
        if let Some(runtime) = &self.mutation {
            sources.history = runtime.diagnostic_history();
        }
        sources.thermal_segments = self.mailbox.sealed_segments();
        #[cfg(all(
            not(test),
            any(
                feature = "service-thermal-convergence-v1",
                feature = "service-hyperboost-v1"
            )
        ))]
        {
            sources.hyperboost_ownership = Some(super::thermal_mutation::hyperboost_ownership());
        }
        sources
    }
    #[cfg(feature = "service-mailbox-observation-v1")]
    fn verify_device(&mut self) -> Option<super::Reconciling> {
        let publisher = self.inner.publisher.as_ref()?;
        let (deadline, observe) = self.mailbox.verification_read(publisher)?;
        Some(Box::pin(async move {
            // As the convergence loop's read: bounded by its deadline, and a
            // failed or late read changes nothing, so the tick goes on. With a
            // writer only fatal admission evidence ends the Service; without
            // one the job's only errors are its publication's, which end it
            // on an ObserveState too.
            let outcome = timeout_at(deadline, observe).await;
            #[cfg(feature = "service-thermal-mutation-v1")]
            if let Ok(Err(error)) = outcome
                && super::thermal_mutation::is_fatal_admission(&error)
            {
                return Err(error);
            }
            #[cfg(not(feature = "service-thermal-mutation-v1"))]
            outcome.unwrap_or(Ok(None))?;
            Ok(())
        }))
    }
    #[cfg(feature = "service-profile-triggers-v1")]
    fn reconcile_lifecycle(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let publisher = self.inner.publisher.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            // Managed classifies the adapter before anything else of its
            // periodic pass, so a changed class is reconciled below.
            #[cfg(feature = "service-power-observation-v1")]
            if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                runtime.observe_power_class(reader, &publisher).await?;
            }
            // Owned HyperBoost whose cooling pad left, before the
            // reconciliation, which applies the saved intent its exit owes.
            #[cfg(all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1"))]
            let exited = runtime.leave_without_pad(&mailbox).await?;
            // The latest status is cloned only for an attempt that runs.
            let status = || publisher.borrow().active.clone();
            if let Some(status) = runtime.reconcile_lifecycle(&mailbox, status).await? {
                publish_reconciled(&publisher, &mailbox, status)?;
            }
            // The exit published nothing, and a locked session's
            // reconciliation waits for the unlock.
            #[cfg(all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1"))]
            if exited {
                observe_now(&mailbox, &publisher).await?;
            }
            // Then the convergence loop, which may ask for its own periodic
            // read (D5): outside any ObserveState, so it requests no live
            // reading.
            #[cfg(feature = "service-thermal-convergence-v1")]
            {
                let status = || publisher.borrow().active.clone();
                let converged = runtime.converge(&mailbox, status).await?;
                if let Some(status) = converged.snapshot {
                    publish_reconciled(&publisher, &mailbox, status)?;
                }
                if converged.observe {
                    observe_now(&mailbox, &publisher).await?;
                }
            }
            Ok(())
        }))
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn reconcile_laptop_controls(
        &mut self,
        caller: Caller,
        sid: String,
        deadline: Instant,
    ) -> Option<super::Recovering> {
        let runtime = self.mutation.clone()?;
        let publisher = self.inner.publisher.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            let Some(recovery) = runtime
                .reconcile_observed(&mailbox, caller, &sid, deadline)
                .await?
            else {
                return Ok(false);
            };
            // Managed publishes what it read with its message
            // (`PublishLaptopControlReadback`), as a one-shot request's
            // reconciliation does; the observation's final message follows
            // its read (`finish_laptop_recovery`).
            if let Some(message) = recovery.read_message() {
                publish_recovery(&publisher, &mailbox, message)?;
            }
            Ok(true)
        }))
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn finish_laptop_recovery(&mut self, status: Snapshot) -> io::Result<Snapshot> {
        let (Some(runtime), Some(publisher)) = (&self.mutation, &self.inner.publisher) else {
            return Ok(status);
        };
        let message = runtime.recovery_message(&self.mailbox);
        publish_recovery(publisher, &self.mailbox, &message)?;
        Ok(status.with_one_shot_message(&message))
    }
    #[cfg(feature = "service-fan-mutation-v2")]
    fn settle_open_row(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let publisher = self.inner.publisher.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            if runtime.settle_open_row(&mailbox).await? {
                let latest = publisher.borrow().active.clone();
                publish_reconciled(&publisher, &mailbox, latest)?;
            }
            Ok(())
        }))
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn reconcile_paused_laptop_controls(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let publisher = self.inner.publisher.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            let Some(recovery) = runtime.reconcile_paused(&mailbox).await? else {
                return Ok(());
            };
            // No observation follows, so the reconciliation publishes what
            // it read with the recovery's final message, and a record it
            // left as it was publishes nothing new.
            if recovery.changed() {
                let message = runtime.recovery_message(&mailbox);
                publish_recovery(&publisher, &mailbox, &message)?;
            }
            Ok(())
        }))
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn low_power_wake(&self) -> Option<Arc<tokio::sync::Notify>> {
        self.origin.low_power_wake()
    }
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn fan_stop_wake(&self) -> Option<watch::Receiver<u64>> {
        Some(self.mutation.as_ref()?.fan_stop_service()?.changes())
    }
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn maintain_fan_stop(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let publisher = self.inner.publisher.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            // Only fatal admission evidence stops the Service. A changed
            // controller status is published on the latest one.
            let maintained = runtime.maintain_fan_stop(&mailbox).await?;
            if maintained.changed {
                let latest = publisher.borrow().active.clone();
                publish_reconciled(&publisher, &mailbox, latest)?;
            }
            // A message is one publication's, as a one-shot reply's is: the
            // projection composes the status message anew each time.
            if let Some(message) = maintained.message {
                let mut latest = publisher.borrow().active.clone();
                // The public and device facts as they are now
                // (`ReadSource::project_public`, `ReadSource::project_device`).
                if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                    latest = reader.project_device(reader.project_public(latest));
                }
                publish_next(&publisher, latest.with_status_message(message))?;
            }
            // The `canStop` supply read: one observation on the read lane,
            // as the convergence loop's own read is made, carrying the
            // supply query and no live reading. A busy reader skips it and the
            // next pass asks again; a failed or late read is no reading, and
            // bounds the next one as a read would (`Supply::refresh_due`).
            if maintained.observe {
                use super::mailbox_read::fan_stop_supply::{REFRESH_BUDGET, scope_fan_stop_supply};
                let deadline = Instant::now() + REFRESH_BUDGET;
                let current = publisher.borrow().active.clone();
                let observe =
                    scope_fan_stop_supply(|| mailbox.observe(current, deadline, publisher.clone()));
                if let Ok(Err(error)) = timeout_at(deadline, observe).await
                    && super::thermal_mutation::is_fatal_admission(&error)
                {
                    return Err(error);
                }
            }
            Ok(())
        }))
    }
    #[cfg(feature = "service-fan-stop-automatic-v1")]
    fn monitor_fan_stop(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let publisher = self.inner.publisher.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            // The run judges the latest publication: its confirmed preset,
            // its potential controllers and the fan intent it shows.
            let status = publisher.borrow().active.clone();
            if runtime.automatic_fan_stop(&mailbox, &status).await? {
                let latest = publisher.borrow().active.clone();
                publish_reconciled(&publisher, &mailbox, latest)?;
            }
            Ok(())
        }))
    }
    #[cfg(feature = "service-fan-curve-v1")]
    fn maintain_fan_curve(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let publisher = self.inner.publisher.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            // Each judgement reads the latest publication.
            let status = || publisher.borrow().active.clone();
            let curved = runtime.maintain_fan_curve(&mailbox, status).await?;
            if let Some(status) = curved.snapshot {
                publish_reconciled(&publisher, &mailbox, status)?;
            }
            // Managed publishes only the fail-safe messages: one
            // publication's, as a Fan Stop pass's message is.
            if let Some(message) = curved.message {
                let mut latest = publisher.borrow().active.clone();
                if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                    latest = reader.project_device(reader.project_public(latest));
                }
                publish_next(&publisher, latest.with_status_message(message))?;
            }
            Ok(())
        }))
    }
    #[cfg(feature = "service-cooling-pad-v1")]
    fn cooling_pad(&mut self) -> Option<super::cooling_pad::Port> {
        Some(super::cooling_pad::Port {
            pad: self.mutation.as_ref()?.cooling_pad()?,
            publisher: self.inner.publisher.clone()?,
            mailbox: self.mailbox.clone(),
        })
    }
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fn release_fan_stop(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            runtime.stop_fan_stop(&mailbox).await;
            Ok(())
        }))
    }
    #[cfg(feature = "service-lighting-v1")]
    fn maintain_lighting(&mut self, now: Instant) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let mailbox = self.mailbox.clone();
        // A frame failure continues the loop; only fatal admission evidence
        // stops the Service. A keepalive changes no published member.
        #[cfg(feature = "service-lighting-input-v1")]
        let publisher = self.inner.publisher.clone();
        Some(Box::pin(async move {
            runtime.maintain_lighting(&mailbox, now).await?;
            // A recovery or a failed stream frame changed the ownership, or
            // the lighting ownership has a message to publish.
            #[cfg(feature = "service-lighting-input-v1")]
            if let Some(publisher) = publisher {
                #[cfg(feature = "service-lighting-restore-v1")]
                let notice = runtime.take_lighting_notice();
                #[cfg(not(feature = "service-lighting-restore-v1"))]
                let notice = None;
                if runtime.take_lighting_republish() | notice.is_some() {
                    republish_lighting(&publisher, &mailbox, notice)?;
                }
            }
            Ok(())
        }))
    }
    #[cfg(feature = "service-lighting-v1")]
    fn lighting_stream(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        Some(Box::pin(async move { runtime.run_lighting_stream().await }))
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn maintain_driver_mode(&mut self) -> Option<super::Reconciling> {
        let runtime = self.mutation.clone()?;
        let mailbox = self.mailbox.clone();
        Some(Box::pin(async move {
            // A step failure continues the loop (managed `RunStepAsync`); only
            // fatal admission evidence stops the Service. The step publishes
            // through the read cadence every status projects
            // (`ReadSource::record_driver_mode`). A new suspend generation
            // is prepared first (managed `PrepareForLowPowerCoreAsync`).
            runtime.prepare_for_low_power(&mailbox).await?;
            runtime.maintain_driver_mode(&mailbox).await
        }))
    }
    fn process_power_source(&mut self) -> Pending<'_, ()> {
        Box::pin(async move {
            #[cfg_attr(
                not(feature = "service-mailbox-observation-v1"),
                allow(unused_variables)
            )]
            let ended = self.inner.end_retained_host()?;
            #[cfg(feature = "service-mailbox-observation-v1")]
            if ended {
                Self::decorate_metadata(&self.inner, &self.mailbox)?;
            }
            let epoch = self.origin.power_epoch();
            // Whether the temporary-charge source event below already
            // attempted this tick's Windows power observation.
            #[cfg_attr(not(feature = "service-temporary-charge-v1"), allow(unused_mut))]
            let mut observed = false;
            #[cfg(feature = "service-temporary-charge-v1")]
            if let (Some(runtime), Some(epoch)) = (&self.mutation, epoch) {
                let needed = match runtime.temporary_event_needed(&self.mailbox, epoch) {
                    Ok(needed) => needed,
                    Err(error) if super::thermal_storage::is_release_deferred(&error) => false,
                    Err(error) => return Err(error),
                };
                if let Some(update) = runtime.take_release_notice()? {
                    self.origin.verify()?;
                    self.publish_battery_update(update)?;
                }
                if needed {
                    self.origin.verify()?;
                    // One observation per tick: with or without evidence, the
                    // power-source pass below does not refresh again.
                    observed = true;
                    if let Some(power) = Self::observe_power(&mut self.inner, &self.mailbox).await?
                    {
                        let battery = power == Power::Battery;
                        let known_source = power != Power::Unknown;
                        // The SCM ingress already advanced the fence. Coalesce
                        // hints by epoch; metadata never authorizes a HID write.
                        if known_source {
                            runtime.temporary_event_observed(epoch, battery);
                        }
                        if battery {
                            // The cancel rereads the epoch to tell a refusal
                            // caused by a later notice from a current one.
                            let update = match runtime
                                .battery_source_event(self.mailbox.clone(), epoch, &|| {
                                    self.origin.power_epoch()
                                })
                                .await
                            {
                                Ok(update) => update,
                                Err(error)
                                    if super::thermal_storage::is_release_deferred(&error) =>
                                {
                                    None
                                }
                                Err(error) => return Err(error),
                            };
                            if let Some(update) = update {
                                self.publish_battery_update(update)?;
                            }
                            if let Some(update) = runtime.take_release_notice()? {
                                self.publish_battery_update(update)?;
                            }
                        }
                    }
                    self.origin.verify()?;
                }
            }
            self.publish_power_source(epoch, observed).await
        })
    }

    #[cfg(feature = "service-lighting-input-v1")]
    fn lighting_input(&mut self) -> Option<std::rc::Rc<super::thermal_mutation::LightingInput>> {
        let runtime = self.mutation.clone()?;
        let publisher = self.inner.publisher.clone()?;
        Some(lighting_input_handle(
            runtime,
            self.mailbox.clone(),
            publisher,
        ))
    }

    #[cfg(feature = "service-thermal-mutation-v1")]
    fn mutate(
        &mut self,
        caller: Caller,
        sid: String,
        request: crate::service_status::StatusRequest,
        deadline: Instant,
    ) -> super::Mutation {
        let Some(runtime) = self.mutation.clone() else {
            return Box::pin(async {
                Ok((
                    super::thermal_mutation::Outcome::blocked(
                        "Signed mutation runtime is unavailable.",
                    ),
                    None,
                ))
            });
        };
        let mailbox = self.mailbox.clone();
        let publisher = self.inner.publisher.clone();
        Box::pin(async move {
            // Managed `SetDisplayBrightnessHidUsageAsync`: one usage under the
            // thermal gate. It reads no status, stores nothing and changes no
            // status member, so it needs no publication and none follows.
            #[cfg(feature = "service-brightness-hid-usage-v1")]
            if let Some(usage) = request.display_brightness_hid_usage() {
                let outcome = runtime
                    .set_display_brightness_hid_usage(mailbox, caller, sid, usage, deadline)
                    .await?;
                return Ok((outcome, None));
            }
            let Some(publisher) = publisher else {
                return Ok((
                    super::thermal_mutation::Outcome::blocked("Status is not initialized."),
                    None,
                ));
            };
            // Managed's lighting policy ladders and the OpenBlade control mode
            // (`lighting_policy`), after the initialization check managed's
            // `EnsureInitialized` makes, so no save completes unpublished.
            // Each reads the latest published status where managed reads its
            // cached one; a saved control mode is projected again for this
            // user and published with managed's message.
            // The playback mute indicator: managed's unary lighting input, which
            // the active console session's Agent alone may send (the stream
            // connections check the same pair per request).
            #[cfg(feature = "service-lighting-input-v1")]
            if matches!(
                request,
                crate::service_status::StatusRequest::SetPlaybackMuteIndicator { .. }
            ) {
                if caller.access()? != 0 {
                    return Ok((
                        super::thermal_mutation::Outcome {
                            status: 3,
                            message:
                                "Another Windows session currently controls OpenBlade hardware."
                                    .into(),
                        },
                        None,
                    ));
                }
                let input = lighting_input_handle(runtime, mailbox, publisher);
                return Ok((input.serve(&request, caller, &sid).await?, None));
            }
            #[cfg(feature = "service-lighting-policy-v1")]
            if let Some(policy) = super::thermal_mutation::LightingPolicyRequest::of(&request) {
                #[cfg(feature = "service-dynamic-lighting-v1")]
                let advisory = matches!(
                    policy,
                    super::thermal_mutation::LightingPolicyRequest::Advisory { .. }
                );
                let view = || publisher.borrow().active.lighting_view();
                let (outcome, changed) = runtime
                    .lighting_policy(&mailbox, caller, &sid, policy, &view)
                    .await?;
                if !changed {
                    return Ok((outcome, None));
                }
                let mut status = publisher.borrow().active.clone();
                if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                    status = reader.current_policy(status)?;
                }
                // Managed publishes a recorded observation only when it
                // changes the status, whose message it leaves alone.
                #[cfg(feature = "service-dynamic-lighting-v1")]
                if advisory {
                    let unchanged = status.dynamic_lighting_advisory()
                        == publisher.borrow().active.dynamic_lighting_advisory();
                    if unchanged {
                        return Ok((outcome, None));
                    }
                    return Ok((outcome, Some(publish_next(&publisher, status)?)));
                }
                let status = publish_next(
                    &publisher,
                    status.with_lighting_policy_message(&outcome.message),
                )?;
                return Ok((outcome, Some(status)));
            }
            if let Some(battery) = request.battery_request() {
                let request_id = request.header().1.to_owned();
                let (outcome, update) = runtime
                    .apply_battery(mailbox.clone(), caller, sid, request_id, battery, deadline)
                    .await?;
                if let Some(update) = update {
                    // Only the battery/intent result is rebased after the gate.
                    // Preserve current unrelated facts, diagnostics and witness age.
                    let applied = update.apply(publisher.borrow().active.clone());
                    let status = rebased_battery_status(&publisher, &mailbox, applied)?;
                    publisher.send_replace(Arc::new(Publication {
                        inactive: status.inactive_mutation(),
                        active: status.clone(),
                    }));
                    return Ok((outcome, Some(status)));
                }
                return Ok((outcome, None));
            }
            match request {
                crate::service_status::StatusRequest::SetFanOverride {
                    request_id,
                    value,
                    settings,
                    ..
                } => {
                    let status = publisher.borrow().active.clone();
                    let (outcome, status) = runtime
                        .apply_fan(
                            mailbox.clone(),
                            super::thermal_mutation::FanRequest {
                                caller,
                                sid,
                                request: request_id,
                                value,
                                settings,
                                deadline,
                                status,
                                #[cfg(feature = "service-fan-curve-v1")]
                                curve: None,
                                #[cfg(feature = "service-profile-triggers-v1")]
                                transition: None,
                            },
                        )
                        .await?;
                    if let Some(status) = status {
                        let mut status = mailbox.rebase_mutation(&status, &publisher.borrow().active);
                        if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                            // The fan step projected its own thermal policy; the
                            // rest, the saved Battery family and the drift its
                            // readback confirmed included, is projected as every
                            // other status's is.
                            status = reader.project_beside_thermal(status)?;
                            reader.retain_mutation(&status);
                        }
                        status.set_observation_revision(
                            publisher
                                .borrow()
                                .active
                                .revision()
                                .checked_add(1)
                                .ok_or_else(|| invalid("status revision exhausted"))?,
                        );
                        publisher.send_replace(Arc::new(Publication {
                            inactive: status.inactive_mutation(),
                            active: status.clone(),
                        }));
                        Ok((outcome, Some(status)))
                    } else {
                        Ok((outcome, None))
                    }
                }
                #[cfg(not(feature = "service-profile-triggers-v1"))]
                crate::service_status::StatusRequest::ReportApplicationContext {
                    instance_id,
                    sequence,
                    executable_path,
                    ..
                } => Ok((
                    runtime.application(caller, sid, instance_id, sequence, executable_path),
                    None,
                )),
                #[cfg(feature = "service-profile-triggers-v1")]
                crate::service_status::StatusRequest::ReportApplicationContext {
                    request_id,
                    instance_id,
                    sequence,
                    executable_path,
                    ..
                } => {
                    let status = publisher.borrow().active.clone();
                    let (outcome, status) = runtime
                        .application(
                            mailbox.clone(),
                            caller,
                            sid,
                            request_id,
                            instance_id,
                            sequence,
                            executable_path,
                            deadline,
                            status,
                        )
                        .await?;
                    // Only a reconciliation the report triggered returns a
                    // status, published as a performance request's is.
                    let Some(status) = status else {
                        return Ok((outcome, None));
                    };
                    let status = publish_reconciled(&publisher, &mailbox, status)?;
                    Ok((outcome, Some(status)))
                }
                #[cfg(feature = "service-thermal-convergence-v1")]
                crate::service_status::StatusRequest::ReapplyChangedSettings {
                    request_id, ..
                } => {
                    let status = publisher.borrow().active.clone();
                    // The latest status, projected again with the ledger the
                    // rearm left, published before any step runs.
                    let republish = || {
                        let latest = publisher.borrow().active.clone();
                        publish_reconciled(&publisher, &mailbox, latest).map(drop)
                    };
                    let reapplied = runtime
                        .reapply_changed(
                            mailbox.clone(),
                            caller,
                            sid,
                            request_id,
                            deadline,
                            status,
                            &republish,
                        )
                        .await?;
                    // Managed `ReapplyChangedSettingsAsync` records its result.
                    #[cfg(feature = "service-diagnostics-export-v1")]
                    runtime.record_request(None, &reapplied.outcome);
                    let Some(status) = reapplied.snapshot else {
                        return Ok((reapplied.outcome, None));
                    };
                    let status = publish_reconciled(&publisher, &mailbox, status)?;
                    Ok((reapplied.outcome, Some(status)))
                }
                #[cfg(feature = "service-profiles-v1")]
                crate::service_status::StatusRequest::UpdateProfiles {
                    request_id,
                    profiles,
                    ..
                } => {
                    let Some(profiles) = profiles.profiles().cloned() else {
                        return Ok((
                            super::thermal_mutation::Outcome::blocked(
                                "Unsupported mutation operation.",
                            ),
                            None,
                        ));
                    };
                    let status = publisher.borrow().active.clone();
                    let saved = runtime
                        .update_profiles(
                            mailbox.clone(),
                            caller,
                            sid,
                            request_id,
                            &profiles,
                            deadline,
                            status,
                        )
                        .await?;
                    if !saved.stored {
                        return Ok((saved.outcome, None));
                    }
                    // Managed publishes the saved set with its Stored reply.
                    // Start from the latest status, rebased with any
                    // reconciliation result, and project this user again.
                    let mut status = match saved.snapshot {
                        Some(status) => mailbox.rebase_mutation(&status, &publisher.borrow().active),
                        None => publisher.borrow().active.clone(),
                    };
                    if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                        status = reader.current_policy(status)?;
                        // The lighting restore's confirmed members, as the
                        // suppression requests publish theirs.
                        #[cfg(feature = "service-lighting-policy-v1")]
                        {
                            status = reader.project_lighting(status, saved.reading);
                        }
                        reader.retain_mutation(&status);
                    }
                    status.set_observation_revision(
                        publisher
                            .borrow()
                            .active
                            .revision()
                            .checked_add(1)
                            .ok_or_else(|| invalid("status revision exhausted"))?,
                    );
                    publisher.send_replace(Arc::new(Publication {
                        inactive: status.inactive_mutation(),
                        active: status.clone(),
                    }));
                    Ok((saved.outcome, Some(status)))
                }
                #[cfg(feature = "service-profile-triggers-v1")]
                crate::service_status::StatusRequest::SetThermalControlPolicy { .. }
                | crate::service_status::StatusRequest::AcknowledgeThermalPolicyUpgradeDisclosure {
                    ..
                } => {
                    use super::thermal_storage::PolicyChange;
                    let change = match request {
                        crate::service_status::StatusRequest::SetThermalControlPolicy {
                            policy,
                            ..
                        } => PolicyChange::Set(policy),
                        _ => PolicyChange::Acknowledge,
                    };
                    let (outcome, stored) = runtime
                        .set_thermal_policy(mailbox.clone(), caller, sid, change)
                        .await?;
                    if !stored {
                        return Ok((outcome, None));
                    }
                    // Managed publishes the new convergence status with its
                    // Stored reply: project this user again on the latest.
                    let mut status = publisher.borrow().active.clone();
                    if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                        status = reader.current_policy(status)?;
                        reader.retain_mutation(&status);
                    }
                    status.set_observation_revision(
                        publisher
                            .borrow()
                            .active
                            .revision()
                            .checked_add(1)
                            .ok_or_else(|| invalid("status revision exhausted"))?,
                    );
                    publisher.send_replace(Arc::new(Publication {
                        inactive: status.inactive_mutation(),
                        active: status.clone(),
                    }));
                    Ok((outcome, Some(status)))
                }
                #[cfg(feature = "service-fan-stop-v1")]
                crate::service_status::StatusRequest::SetFanStopMode { .. }
                | crate::service_status::StatusRequest::SetFanStopSettings { .. }
                | crate::service_status::StatusRequest::ResumeAutomaticFanStop { .. }
                | crate::service_status::StatusRequest::SetBatterySaverFanStop { .. } => {
                    use super::thermal_mutation::FanStopRequest;
                    use crate::service_status::StatusRequest as Request;
                    let request = match request {
                        Request::SetFanStopMode { mode, .. } => FanStopRequest::Mode(mode),
                        Request::SetFanStopSettings { settings, .. } => FanStopRequest::Settings(
                            crate::service_status::fan_stop::decode_settings(&settings)?,
                        ),
                        Request::SetBatterySaverFanStop { enabled, .. } => {
                            FanStopRequest::BatterySaver(enabled)
                        }
                        _ => FanStopRequest::Resume,
                    };
                    let observed = publisher.borrow().active.clone();
                    let (outcome, changed) = runtime
                        .fan_stop(mailbox.clone(), caller, sid, request, observed, deadline)
                        .await?;
                    if !changed {
                        return Ok((outcome, None));
                    }
                    // Managed publishes the saved settings, profile and
                    // automation state with its reply: project this user
                    // again on the latest status.
                    let latest = publisher.borrow().active.clone();
                    let status = publish_reconciled(&publisher, &mailbox, latest)?;
                    Ok((outcome, Some(status)))
                }
                // Managed `SetFirmwareCompatibilityOverrideAsync`
                // (`Runtime::set_firmware_override`): it publishes the saved
                // value with its reply, so this user is projected again on
                // the latest status.
                #[cfg(feature = "service-firmware-override-v1")]
                crate::service_status::StatusRequest::SetFirmwareCompatibilityOverride {
                    enabled,
                    ..
                } => {
                    let (outcome, stored) = runtime
                        .set_firmware_override(mailbox.clone(), caller, sid, enabled)
                        .await?;
                    if !stored {
                        return Ok((outcome, None));
                    }
                    let latest = publisher.borrow().active.clone();
                    let status = publish_reconciled(&publisher, &mailbox, latest)?;
                    // Managed `SetFirmwareCompatibilityOverrideAsync` records
                    // each stored change.
                    #[cfg(feature = "service-diagnostics-export-v1")]
                    runtime.record_request(None, &outcome);
                    Ok((outcome, Some(status)))
                }
                // Managed `SetLightingSuppressionAsync` and
                // `SetExternalLightingOverridePolicyAsync`
                // (`lighting_suppression`). A policy change publishes the
                // saved preferences with managed's message, and an apply the
                // lighting members it confirmed.
                #[cfg(feature = "service-lighting-policy-v1")]
                request @ (crate::service_status::StatusRequest::SetLightingSuppression { .. }
                | crate::service_status::StatusRequest::SetExternalLightingOverridePolicy {
                    ..
                }) => {
                    let (lit, message) = match request.lighting_suppression() {
                        Some(suppression) => (
                            runtime
                                .set_lighting_suppression(
                                    &mailbox,
                                    caller,
                                    &sid,
                                    suppression,
                                    deadline,
                                )
                                .await?,
                            None,
                        ),
                        None => {
                            let crate::service_status::StatusRequest::SetExternalLightingOverridePolicy {
                                enabled,
                                ..
                            } = request
                            else {
                                return Err(io::ErrorKind::InvalidData.into());
                            };
                            runtime
                                .set_external_override_policy(
                                    &mailbox, caller, &sid, enabled, deadline,
                                )
                                .await?
                        }
                    };
                    if !lit.publish && message.is_none() {
                        return Ok((lit.outcome, None));
                    }
                    let mut status = publisher.borrow().active.clone();
                    if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                        status = reader.current_policy(status)?;
                        status = reader.project_lighting(status, lit.reading());
                    }
                    if let Some(message) = message {
                        status = status.with_lighting_policy_message(message);
                    }
                    let status = publish_next(&publisher, status)?;
                    Ok((lit.outcome, Some(status)))
                }
                // Managed `SetLightingOverrideAsync` (`Runtime::set_lighting`),
                // `StepKeyboardBrightnessAsync` and `SetLightingRefreshRateAsync`
                // (`lighting_controls`). Its status projects the stored
                // override and what the job left the confirmed lighting
                // members. Each request classifies power in its own job, so
                // it reads no status taken before the gate.
                #[cfg(feature = "service-lighting-v1")]
                crate::service_status::StatusRequest::SetLightingOverride { .. }
                | crate::service_status::StatusRequest::StepKeyboardBrightness { .. }
                | crate::service_status::StatusRequest::SetLightingRefreshRate { .. } => {
                    use crate::service_status::StatusRequest as Request;
                    let lit = match request {
                        Request::SetLightingOverride { value, .. } => {
                            runtime
                                .set_lighting(
                                    mailbox.clone(),
                                    super::thermal_mutation::LightingRequest {
                                        caller,
                                        sid,
                                        value: value.value().cloned(),
                                        deadline,
                                    },
                                )
                                .await?
                        }
                        #[cfg(feature = "service-profiles-v1")]
                        Request::StepKeyboardBrightness {
                            direction,
                            lifetime,
                            ..
                        } => {
                            // Validated defined at decode (`StatusRequest::validate`).
                            let lifetime = super::thermal_mutation::step_lifetime(lifetime)
                                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
                            runtime
                                .step_keyboard_brightness(
                                    mailbox.clone(),
                                    super::thermal_mutation::StepRequest {
                                        caller,
                                        sid,
                                        increase: direction == 1,
                                        lifetime,
                                        deadline,
                                    },
                                )
                                .await?
                        }
                        #[cfg(feature = "service-profiles-v1")]
                        Request::SetLightingRefreshRate { refresh_rate, .. } => {
                            let rate = crate::discovery::performance::RefreshRate::from_wire(
                                refresh_rate,
                            )
                            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
                            runtime
                                .set_lighting_refresh_rate(&mailbox, caller, &sid, rate, deadline)
                                .await?
                        }
                        _ => return Err(io::ErrorKind::InvalidData.into()),
                    };
                    if !lit.publish {
                        return Ok((lit.outcome, None));
                    }
                    let mut status = publisher.borrow().active.clone();
                    if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                        status = reader.current_policy(status)?;
                        let brightness = lit.confirmation.brightness;
                        let logo = lit
                            .confirmation
                            .logo
                            .map(|mode| mode.map(super::thermal_mutation::logo_wire));
                        reader.record_lighting(brightness, logo);
                        status = status.with_lighting_reading(brightness, logo);
                    }
                    let status = publish_next(&publisher, status)?;
                    Ok((lit.outcome, Some(status)))
                }
                // Managed `ApplyOneShotLaptopControlAsync`
                // (`Runtime::apply_one_shot`). Its reply carries no status;
                // what it read and managed's message are published with the
                // next revision.
                #[cfg(feature = "service-one-shot-laptop-controls-v1")]
                crate::service_status::StatusRequest::ApplyOneShotLaptopControl {
                    value, ..
                } => {
                    // Validated well formed at decode (`StatusRequest::validate`).
                    let setting = value
                        .setting()
                        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
                    let latest = publisher.clone();
                    let reply = runtime
                        .apply_one_shot(
                            mailbox.clone(),
                            super::thermal_mutation::OneShotRequest {
                                caller,
                                sid,
                                setting,
                                deadline,
                                current: Box::new(move || latest.borrow().active.clone()),
                            },
                        )
                        .await?;
                    let Some(message) = reply.published else {
                        return Ok((reply.outcome, None));
                    };
                    let mut status = publisher.borrow().active.clone();
                    if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                        status = reader.current_policy(status)?;
                    }
                    let status = publish_next(&publisher, status.with_one_shot_message(&message))?;
                    Ok((reply.outcome, Some(status)))
                }
                crate::service_status::StatusRequest::SetPerformanceOverride {
                    request_id,
                    value,
                    ..
                } => {
                    let status = publisher.borrow().active.clone();
                    let (outcome, status) = runtime
                        .apply(
                            mailbox.clone(),
                            caller,
                            sid,
                            request_id,
                            value,
                            deadline,
                            status,
                        )
                        .await?;
                    if let Some(status) = status {
                        let mut status = mailbox.rebase_mutation(&status, &publisher.borrow().active);
                        if let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox {
                            status = reader.current_policy(status)?;
                            reader.retain_mutation(&status);
                        }
                        status.set_observation_revision(
                            publisher
                                .borrow()
                                .active
                                .revision()
                                .checked_add(1)
                                .ok_or_else(|| invalid("status revision exhausted"))?,
                        );
                        publisher.send_replace(Arc::new(Publication {
                            inactive: status.inactive_mutation(),
                            active: status.clone(),
                        }));
                        Ok((outcome, Some(status)))
                    } else {
                        Ok((outcome, None))
                    }
                }
                #[cfg(feature = "service-performance-shortcut-v1")]
                crate::service_status::StatusRequest::CyclePerformanceShortcut {
                    request_id,
                    source,
                    ..
                } => {
                    // The codec admits only a defined source.
                    let source = super::thermal_mutation::ShortcutSource::from_wire(source)
                        .ok_or_else(|| invalid("performance shortcut source is undefined"))?;
                    let status = publisher.borrow().active.clone();
                    let (outcome, status) = runtime
                        .cycle_shortcut(
                            mailbox.clone(),
                            caller,
                            sid,
                            request_id,
                            source,
                            deadline,
                            status,
                        )
                        .await?;
                    let Some(status) = status else {
                        return Ok((outcome, None));
                    };
                    let status = publish_reconciled(&publisher, &mailbox, status)?;
                    Ok((outcome, Some(status)))
                }
                // Managed `SetHyperBoostCoreAsync`: one owned entry or exit
                // under the thermal gate (`Runtime::set_hyperboost`).
                #[cfg(feature = "service-hyperboost-v1")]
                crate::service_status::StatusRequest::SetHyperBoost {
                    request_id,
                    enabled,
                    ..
                } => {
                    let status = publisher.borrow().active.clone();
                    let (outcome, status) = runtime
                        .set_hyperboost(
                            mailbox.clone(),
                            caller,
                            sid,
                            request_id,
                            enabled,
                            deadline,
                            status,
                        )
                        .await?;
                    let Some(status) = status else {
                        return Ok((outcome, None));
                    };
                    let status = publish_reconciled(&publisher, &mailbox, status)?;
                    Ok((outcome, Some(status)))
                }
                // Managed `SetGpuClockTuningAsync`: the GPU half alone, with its
                // override stored once the readback confirmed
                // (`Runtime::set_gpu_clock_tuning`).
                #[cfg(feature = "service-gpu-clock-tuning-v1")]
                crate::service_status::StatusRequest::SetGpuClockTuning {
                    request_id,
                    value,
                    lifetime,
                    ..
                } => {
                    let status = publisher.borrow().active.clone();
                    let (outcome, status) = runtime
                        .set_gpu_clock_tuning(
                            mailbox.clone(),
                            caller,
                            sid,
                            request_id,
                            value,
                            lifetime,
                            deadline,
                            status,
                        )
                        .await?;
                    let Some(status) = status else {
                        return Ok((outcome, None));
                    };
                    let status = publish_reconciled(&publisher, &mailbox, status)?;
                    Ok((outcome, Some(status)))
                }
                // Managed `RecoverHyperBoostRestoreAsync`: native answers from
                // managed's ownership journal and writes nothing, so no
                // status follows (`Runtime::recover_hyperboost_restore`).
                #[cfg(feature = "service-hyperboost-v1")]
                crate::service_status::StatusRequest::RecoverHyperBoostRestore { .. } => {
                    Ok((runtime.recover_hyperboost_restore(caller).await?, None))
                }
                // Managed publishes the preview without the operation gate: it
                // stores no intent and reads or writes no firmware.
                #[cfg(feature = "service-performance-shortcut-v1")]
                crate::service_status::StatusRequest::SetPerformanceShortcutPreview {
                    session_id,
                    generation,
                    preset,
                    ..
                } => {
                    use super::thermal_mutation::Outcome;
                    if caller.logon != super::Logon::Interactive
                        || caller.control_session != Some(caller.session)
                    {
                        return Ok((
                            Outcome::blocked("The active interactive Windows user is required."),
                            None,
                        ));
                    }
                    let super::mailbox_read::MailboxSource::Reader(reader) = &mailbox else {
                        return Ok((
                            Outcome::blocked("Performance shortcut previews are unavailable."),
                            None,
                        ));
                    };
                    let (message, changed) =
                        reader.set_shortcut_preview(&session_id, generation, preset);
                    let outcome = Outcome {
                        status: 0,
                        message: message.into(),
                    };
                    if !changed {
                        return Ok((outcome, None));
                    }
                    let status = publish_preview(&publisher, reader)?;
                    Ok((outcome, Some(status)))
                }
                _ => Ok((
                    super::thermal_mutation::Outcome::blocked("Unsupported mutation operation."),
                    None,
                )),
            }
        })
    }

    fn observe_performance(&mut self, caller: Caller, deadline: Instant) -> Observation {
        #[cfg(feature = "service-mailbox-observation-v1")]
        {
            if caller.access().ok() != Some(0) {
                return Box::pin(async { Ok(None) });
            }
            self.inner.publisher.as_ref().map_or_else(
                || Box::pin(async { Ok(None) }) as Observation,
                |published| {
                    self.mailbox.observe(
                        published.borrow().active.clone(),
                        deadline,
                        published.clone(),
                    )
                },
            )
        }
        #[cfg(not(feature = "service-mailbox-observation-v1"))]
        {
            let _ = (caller, deadline);
            let reason = "Firmware acquisition is unavailable in this installed metadata runtime.";
            Box::pin(async move { Err(io::Error::new(io::ErrorKind::PermissionDenied, reason)) })
        }
    }
    fn verify_origin(&self) -> io::Result<()> {
        self.origin.verify()
    }
    fn confirm_drained(&self) -> io::Result<()> {
        #[cfg(feature = "service-mailbox-observation-v1")]
        return self.mailbox.confirm_drained();
        #[cfg(not(feature = "service-mailbox-observation-v1"))]
        self.origin.confirm_metadata_drain()
    }
    fn publication_guard(&self) -> std::rc::Rc<dyn Fn() -> io::Result<()>> {
        let origin = self.origin.clone();
        std::rc::Rc::new(move || origin.verify())
    }
    fn snapshot(&mut self, caller: Caller, requested: Instant) -> Pending<'_, Snapshot> {
        Box::pin(async move {
            self.origin.verify()?;
            let value = self.inner.snapshot(caller, requested).await?;
            #[cfg(feature = "service-mailbox-observation-v1")]
            if let Some(publisher) = &self.inner.publisher {
                self.mailbox.decorate(
                    publisher,
                    self.inner
                        .metadata
                        .as_ref()
                        .ok_or_else(|| invalid("metadata not observed"))?
                        .clone(),
                )?;
                let access = caller.access()?;
                let current = publisher.borrow();
                let value = if access == 0 {
                    current.active.clone()
                } else {
                    current.inactive.clone()
                };
                self.origin.verify()?;
                return Ok(value);
            }
            self.origin.verify()?;
            Ok(value)
        })
    }
    fn publications(&self) -> Option<watch::Receiver<Arc<Publication>>> {
        self.inner.publications()
    }
    fn refresh_publications(&mut self) -> Pending<'_, Instant> {
        Box::pin(async move {
            self.origin.verify()?;
            // Expire presentation before a slow metadata observation can defer it.
            #[cfg(feature = "service-mailbox-observation-v1")]
            if let (Some(publisher), Some(metadata)) = (&self.inner.publisher, &self.inner.metadata)
            {
                self.mailbox.decorate(publisher, metadata.clone())?;
            }
            let due = self.inner.refresh_publications().await?;
            #[cfg(feature = "service-mailbox-observation-v1")]
            if let Some(publisher) = &self.inner.publisher {
                self.mailbox.decorate(
                    publisher,
                    self.inner
                        .metadata
                        .as_ref()
                        .ok_or_else(|| invalid("metadata not observed"))?
                        .clone(),
                )?;
            }
            self.origin.verify()?;
            #[cfg(feature = "service-mailbox-observation-v1")]
            let due = self
                .mailbox
                .next_refresh()
                .map_or(due, |expiry| expiry.min(due));
            Ok(due)
        })
    }
    fn drain(&mut self) -> Pending<'_, ()> {
        self.drain_by(Instant::now() + super::SOURCE_DRAIN_TIMEOUT)
    }
    fn drain_by(&mut self, deadline: Instant) -> Pending<'_, ()> {
        // Cleanup remains possible after revocation; retained origin and package
        // guards outlive listener/worker drain. It grants no firmware authority.
        Box::pin(async move {
            self.origin.normal_stop();
            self.origin
                .end_records_by((deadline + super::drain_plan::STOP_RECORDS).into_std());
            // No convergence write is admitted once Stop begins.
            #[cfg(feature = "service-thermal-convergence-v1")]
            if let Some(runtime) = &self.mutation {
                runtime.stop_convergence();
            }
            // Nor any curve step.
            #[cfg(feature = "service-fan-curve-v1")]
            if let Some(runtime) = &self.mutation {
                runtime.stop_fan_curve();
            }
            // The cooling pad is handed back on its own thread while the
            // laptop's cleanup below runs, and its end is awaited last: the
            // accessory never takes the laptop's time.
            #[cfg(feature = "service-cooling-pad-v1")]
            let pad = self
                .mutation
                .as_ref()
                .and_then(|runtime| runtime.cooling_pad())
                .map(|pad| pad.begin_stop(deadline));
            // The observer is told to stop here and awaited last
            // (`retire_observer`). It holds no device handle or gate, so the
            // cleanup below does not depend on it, and an OS call stalled in
            // it must not take the time the keyboard release, the fan
            // handback and the HyperBoost exit are paced to.
            self.inner.begin_drain();
            #[cfg(any(test, feature = "service-hardware-compile-check"))]
            let mut result = match &self.inner.firmware {
                Some(firmware) => firmware.stop().await,
                None => Ok(()),
            };
            #[cfg(not(any(test, feature = "service-hardware-compile-check")))]
            let mut result = Ok(());
            #[cfg(feature = "service-thermal-mutation-v1")]
            if let Some(runtime) = &self.mutation {
                // The owned renderer ends first, without a write, as managed's
                // port disposal stops its stream; a keepalive job still running
                // is cancelled by the mutation worker's stop below. The stream
                // recalls every frame not yet submitted and is awaited, for its
                // own small share of the drain, until none is outstanding
                // (`Runtime::settle_lighting_stream`); a settle it cannot
                // confirm latches the doubt and every step below still runs.
                #[cfg(feature = "service-lighting-v1")]
                {
                    runtime.retire_renderer();
                    runtime.settle_lighting_stream(deadline).await;
                }
                // Managed shutdown order: the keyboard Driver-mode release,
                // then the fan handback. The keyboard's outcome is a diagnostic
                // (`Runtime::driver_mode_release`): only fatal admission
                // evidence and an earlier process's Driver mode left on
                // (`Runtime::driver_mode_left`) fail the Stop, and nothing it
                // does skips the fan step. The first error is kept, and names
                // a HyperBoost left on as well. The fan handback is paced to
                // what is left of the drain (`deadline`), whose end cancels it.
                //
                // One limit is the mutation worker's (`Worker::stop`): the
                // release cancels a job still running, and every job step
                // checks that between its device and OS calls, a HyperBoost
                // request's pad scan included (`Permit::resolve`). A single
                // call that does not return still holds the job thread; the
                // fan handback then waits for it at `drain_active`, and the
                // drain ends at its caller's bound with the steps below
                // not run.
                // Managed releases a held display-brightness usage before
                // the keyboard (`PrepareForShutdownAsync`), within its own
                // budget out of this drain's. Its reply is a diagnostic: it
                // fails and skips nothing (`Runtime::release_display_brightness`).
                #[cfg(feature = "service-brightness-hid-usage-v1")]
                if self.origin.admit_owned_stop().is_ok() {
                    let _ = runtime
                        .release_display_brightness(
                            super::thermal_mutation::BRIGHTNESS_SHUTDOWN_BUDGET,
                            deadline,
                        )
                        .await;
                }
                // An owned HyperBoost exit this Stop overtook between its
                // setters finishes first, as managed's running exit does
                // before its shutdown takes the operation gate. The keyboard
                // release and the fan handback would otherwise find its row
                // unsettled and refuse.
                #[cfg(all(
                    feature = "service-hyperboost-v1",
                    feature = "service-profile-triggers-v1"
                ))]
                {
                    let exit = runtime.join_hyperboost_exit(&self.mailbox).await;
                    if result.is_ok() {
                        result = exit;
                    }
                }
                #[cfg(feature = "service-keyboard-driver-mode-v1")]
                {
                    let keyboard = if self.origin.admit_owned_stop().is_ok() {
                        runtime.release_driver_mode(&self.mailbox).await
                    } else {
                        runtime.refuse_release_driver_mode(&self.mailbox)
                    };
                    if result.is_ok() {
                        result = keyboard;
                    }
                }
                let fans = if self.origin.admit_owned_stop().is_ok() {
                    runtime.stop_fans(&self.mailbox, deadline).await
                } else {
                    runtime.refuse_stop_fans()
                };
                if result.is_ok() {
                    result = fans;
                }
                // Owned HyperBoost leaves last (`Runtime::stop_hyperboost`).
                // Managed exits it first (`PrepareForShutdownAsync`), on the
                // caller's budget, and then gives the keyboard and the fans
                // a separate reserve. Native has the one drain deadline, so
                // the exit goes after them and takes only what they left:
                // - an exit ahead of them could spend their time, and one
                //   that stopped after a setter leaves an unsettled row, at
                //   which the keyboard release and the fan handback both
                //   refuse (`Release::Unsettled`, "remains unresolved"). Last,
                //   no HyperBoost failure, refusal or timeout can skip either;
                // - a fan change OpenBlade still owns refuses every exit, and
                //   the handback closes it without a setter, since HyperBoost
                //   reads Automatic fans.
                // A fan or keyboard failure never skips the exit either: it
                // runs whatever they returned, and only an unsettled journal
                // row, which fences every write, stops it. (A job thread
                // held in one native call is the limit named above.)
                #[cfg(all(
                    feature = "service-hyperboost-v1",
                    feature = "service-profile-triggers-v1"
                ))]
                {
                    let hyperboost = if self.origin.admit_owned_stop().is_ok() {
                        runtime.stop_hyperboost(&self.mailbox, deadline).await
                    } else {
                        runtime.refuse_stop_hyperboost(&self.mailbox)
                    };
                    result = match (result, hyperboost) {
                        (Ok(()), hyperboost) => hyperboost,
                        // Both name what the Stop left on.
                        (Err(first), Err(second))
                            if first.kind() == io::ErrorKind::Other
                                && !super::thermal_mutation::is_fatal_admission(&first) =>
                        {
                            Err(io::Error::other(format!("{first} {second}")))
                        }
                        (first, _) => first,
                    };
                }
            }
            #[cfg(feature = "service-mailbox-observation-v1")]
            {
                let drained = self.mailbox.stop().await;
                if result.is_ok() {
                    result = drained;
                }
            }
            let observer = retire_observer(&mut self.inner.refresh, deadline).await;
            if result.is_ok() {
                result = observer;
            }
            // Only the origin's revocation waits for the pad: its handback
            // needs the origin. It fails no Stop (`Stopping::finish`).
            #[cfg(feature = "service-cooling-pad-v1")]
            if let Some(pad) = pad {
                pad.finish().await;
            }
            self.origin.revoke();
            result
        })
    }
}

/// Whether Windows runs on battery now, for a source-reviewed laptop's
/// reading. As in managed, an unknown power source is not battery.
#[cfg(all(not(test), feature = "service-mailbox-observation-v1"))]
pub(super) fn windows_on_battery() -> bool {
    lifecycle::native::observe().power == lifecycle::PowerSource::Battery
}

#[cfg(not(test))]
fn read_windows(cancel: &AtomicBool) -> Evidence {
    use crate::discovery::{StatusHid, StatusMetadata, observe_status_metadata};
    use openblade_platform_windows::controller_presence::{
        self, DetectionWarning, Scan, process_inventory,
    };

    let power = match lifecycle::native::observe().power {
        lifecycle::PowerSource::Battery => Power::Battery,
        lifecycle::PowerSource::ExternalUnknown => Power::ExternalUnknown,
        lifecycle::PowerSource::Unknown => Power::Unknown,
    };
    let device = match observe_status_metadata(cancel) {
        Ok(StatusMetadata::Unsupported) => DeviceMetadata::Unsupported,
        Ok(StatusMetadata::MatchedHost { model, hid, bios }) => DeviceMetadata::MatchedHost {
            model,
            bios,
            hid: match hid {
                StatusHid::NoCandidate => HidMetadata::NoCandidate,
                StatusHid::Candidate => HidMetadata::Candidate,
                StatusHid::Ambiguous => HidMetadata::Ambiguous,
                StatusHid::Unavailable => HidMetadata::Unavailable,
            },
        },
        Ok(StatusMetadata::Unavailable) | Err(_) => DeviceMetadata::Unavailable,
    };
    if cancel.load(Ordering::Relaxed) {
        return Evidence {
            device,
            power,
            controllers: vec![],
            controller_warning: Some(CONTROLLER_UNKNOWN),
            #[cfg(feature = "service-hyperboost-v1")]
            hyperboost: HyperBoostStatus::UNOBSERVED,
        };
    }
    let inventory = process_inventory::read();
    let rows = inventory.process_rows();
    let processes = if inventory.is_complete() {
        Scan::Complete(&rows)
    } else {
        Scan::Incomplete(&rows)
    };
    // Names can reveal possible controllers. No SCM or LampArray scan and
    // no image provenance means this source cannot establish their absence.
    let controllers = controller_presence::observe(
        processes,
        Scan::Incomplete(&[]),
        None,
        Scan::Incomplete(&[]),
        0,
    );
    let warning = match controllers.warning() {
        Some(DetectionWarning::ServiceScan) => {
            "Competing controller service observation is unavailable."
        }
        _ => CONTROLLER_UNKNOWN,
    };
    Evidence {
        #[cfg(feature = "service-hyperboost-v1")]
        hyperboost: observe_hyperboost(
            &device,
            &controllers,
            // The probes the HyperBoost requests read (`Runtime::native`),
            // composed only with the lifecycle triggers.
            #[cfg(all(not(test), feature = "service-profile-triggers-v1"))]
            Some(&super::thermal_mutation::Probes::native()),
            #[cfg(not(all(not(test), feature = "service-profile-triggers-v1")))]
            None,
            cancel,
        ),
        device,
        power,
        controllers: controllers.potential_controllers().to_vec(),
        controller_warning: Some(warning),
    }
}

/// Managed's HyperBoost status members from one metadata observation.
///
/// - The blocking controllers are this observation's own
///   (`Observation::hyperboost_blockers`), whatever the host.
/// - The pad and managed's ownership journal are read only on the host of
///   the model whose HyperBoost requests native serves
///   (`hyperboost::MODEL`), through the probes those requests read, and only
///   where the composition has them. Managed publishes the pad with a
///   verified device whose capabilities name a HyperBoost access
///   (`ResolvePadlessHyperBoostEligibility`); this status names a HyperBoost
///   access only once a confirmed state identifies the model
///   (`capability_record`), so the matched host stands in for it. Every other host, a
///   failed pad scan and a composition without probes report Unknown and no
///   pending restore.
/// - Both reads run on the observer's thread after its last other check of
///   `cancelled`, so neither starts once it is set, and the pad scan takes
///   the flag: a refresh past its budget and a drain both end the scan
///   instead of waiting for it. A journal that could not be read, or was
///   not read for the cancellation, establishes no pending restore either
///   way (`HyperBoostStatus::resolved`).
#[cfg(feature = "service-hyperboost-v1")]
fn observe_hyperboost(
    device: &DeviceMetadata,
    controllers: &openblade_platform_windows::controller_presence::Observation,
    probes: Option<&super::thermal_mutation::Probes>,
    cancelled: &AtomicBool,
) -> HyperBoostStatus {
    let probes = probes.filter(|_| {
        matches!(device, DeviceMetadata::MatchedHost { model, .. }
            if model == super::thermal_mutation::HYPERBOOST_MODEL)
    });
    let live = || !cancelled.load(Ordering::Relaxed);
    let (pad, journal) = match probes {
        // Native serves no HyperBoost on this host and reads neither probe.
        None => (0, Some((false, false))),
        Some(probes) => (
            if live() {
                probes.eligibility(cancelled)
            } else {
                0
            },
            live().then(|| probes.journal()).flatten(),
        ),
    };
    HyperBoostStatus {
        pad,
        restore_pending: journal.map(|(pending, _)| pending),
        journal_blocked: journal.map(|(_, blocked)| blocked),
        blockers: Some(HyperBoostStatus::blocking(
            controllers.potential_controllers(),
            controllers.hyperboost_blockers(),
        )),
    }
}

#[cfg(test)]
#[path = "status_source_tests.rs"]
mod tests;

#[cfg(test)]
pub(super) use tests::{in_memory_source, in_memory_source_with_firmware};

#[cfg(all(test, feature = "service-mailbox-observation-v1"))]
pub(super) use tests::in_memory_guarded_no_reader;

/// A complete observation that found no controller.
#[cfg(all(test, feature = "service-hyperboost-v1"))]
fn no_controllers() -> openblade_platform_windows::controller_presence::Observation {
    use openblade_platform_windows::controller_presence::{Scan, observe};
    observe(
        Scan::Complete(&[]),
        Scan::Complete(&[]),
        None,
        Scan::Complete(&[]),
        0,
    )
}

/// The injected source's metadata bit for production-like controller
/// evidence: no SCM scan, so a detection warning is always published.
#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
pub(super) const PRODUCTION_CONTROLLERS: u8 = 0x10;
/// The injected source's metadata bit that holds each observation until its
/// refresh budget expires, so the refresh yields no evidence.
#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
pub(super) const OBSERVER_EXPIRES: u8 = 0x20;
/// The injected source's metadata bit that panics each observation, the
/// native observer failure.
#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
pub(super) const OBSERVER_PANICS: u8 = 0x40;

/// The probes the injected source's metadata observer reads for the
/// HyperBoost status members, as `read_windows` reads the native ones.
#[cfg(all(test, feature = "service-hyperboost-v1"))]
pub(super) type InjectedHyperBoost = super::thermal_mutation::Probes;
#[cfg(all(
    test,
    feature = "service-thermal-mutation-v1",
    not(feature = "service-hyperboost-v1")
))]
pub(super) type InjectedHyperBoost = ();
/// The lifecycle ports an injected source serves with, or none.
#[cfg(all(
    test,
    any(
        feature = "service-lifecycle-shutdown-v1",
        feature = "service-session-power-relay-v1"
    )
))]
pub(super) type InjectedLifecycle = super::session_lifecycle::Ports;
#[cfg(all(
    test,
    feature = "service-thermal-mutation-v1",
    not(any(
        feature = "service-lifecycle-shutdown-v1",
        feature = "service-session-power-relay-v1"
    ))
))]
pub(super) type InjectedLifecycle = ();

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
pub(super) fn injected_mutation_source(
    origin: Arc<dyn StatusOrigin>,
    mailbox: super::mailbox_read::MailboxSource,
    runtime: super::thermal_mutation::Runtime,
    metadata: Arc<std::sync::atomic::AtomicU8>,
    // Runs first on each status-observer thread.
    observer: Arc<dyn Fn() + Send + Sync>,
    #[cfg_attr(not(feature = "service-hyperboost-v1"), allow(unused_variables))]
    hyperboost: InjectedHyperBoost,
    #[cfg_attr(
        not(any(
            feature = "service-lifecycle-shutdown-v1",
            feature = "service-session-power-relay-v1"
        )),
        allow(unused_variables)
    )]
    lifecycle: InjectedLifecycle,
) -> Box<dyn StatusSource> {
    let mut source = GuardedStatus {
        origin,
        mailbox,
        mutation: Some(runtime),
        power_epoch: None,
        #[cfg(any(
            feature = "service-lifecycle-shutdown-v1",
            feature = "service-session-power-relay-v1"
        ))]
        lifecycle,
        inner: ObservedStatus::new(move |cancel| {
            observer();
            // The low bits select the metadata; `PRODUCTION_CONTROLLERS`
            // adds the detection warning production evidence always carries.
            let flags = metadata.load(std::sync::atomic::Ordering::Acquire);
            assert!(flags & OBSERVER_PANICS == 0, "injected observer failure");
            while flags & OBSERVER_EXPIRES != 0 && !cancel.load(Ordering::Acquire) {
                std::thread::park_timeout(Duration::from_millis(1));
            }
            let metadata = flags & !(OBSERVER_EXPIRES | OBSERVER_PANICS);
            let device = if metadata & !PRODUCTION_CONTROLLERS == 3 {
                DeviceMetadata::Unavailable
            } else {
                DeviceMetadata::MatchedHost {
                    model: "RZ09-0581".into(),
                    hid: HidMetadata::Candidate,
                    bios: Some("4.01".into()),
                }
            };
            Evidence {
                #[cfg(feature = "service-hyperboost-v1")]
                hyperboost: observe_hyperboost(
                    &device,
                    &no_controllers(),
                    Some(&hyperboost),
                    cancel,
                ),
                device,
                power: match metadata & !PRODUCTION_CONTROLLERS {
                    1 => Power::Battery,
                    4 => Power::Unknown,
                    _ => Power::ExternalUnknown,
                },
                controllers: vec![],
                controller_warning: (metadata & PRODUCTION_CONTROLLERS != 0)
                    .then_some(CONTROLLER_UNKNOWN),
            }
        }),
    };
    source.inner.origin = Some(source.origin.clone());
    #[cfg(feature = "service-brightness-hid-usage-v1")]
    {
        source.inner.brightness = source
            .mutation
            .as_ref()
            .and_then(|runtime| runtime.brightness_lane());
    }
    // A test sets the reader's handle; status shares it, as in production.
    #[cfg(feature = "service-fan-stop-v1")]
    {
        source.inner.fan_stop_startup = source.mailbox.fan_stop_startup();
    }
    Box::new(source)
}
