//! The saved settings in a status whose write capture admits nothing: beside
//! another controller, in a locked session, in low power, and before the
//! first admitted request. Managed loads the active user's configuration when
//! it activates that user, and shows it in every status whatever the write
//! admission (`ServiceControlRuntime.ActivateUserAsync`, `ProjectStatus`).
//!
//! It only reads. Its capture (`Capture::View`) checks the session's exact
//! primary identity and nothing else, and it authorizes no read or write of
//! the device. It uses the cached store when that is the user's, and otherwise
//! a reading of the documents that no later request sees. It never opens,
//! replaces or evicts the store, and it updates nothing a capture updates.
use super::*;

/// The one store this process keeps open, with its user's SID. The next user
/// a request captures takes its place.
#[derive(Default)]
#[cfg_attr(test, allow(dead_code))] // The native factory keeps one; the smaller test builds have no test for it.
pub(in super::super) struct Stores(RefCell<Option<(String, Arc<Storage>)>>);

#[cfg_attr(test, allow(dead_code))]
impl Stores {
    /// The store of `sid` for `capture`: the kept one, or `open(false)`'s,
    /// which is kept from then on. A view opens its own reading instead
    /// (`open(true)`) and leaves the kept store, another user's included,
    /// exactly as it is.
    pub(in super::super) fn serve(
        &self,
        sid: &str,
        capture: Capture,
        open: impl FnOnce(bool) -> io::Result<Arc<Storage>>,
    ) -> io::Result<Arc<Storage>> {
        let mut kept = self.0.borrow_mut();
        if let Some((_, storage)) = kept.as_ref().filter(|(current, _)| current == sid) {
            return Ok(storage.clone());
        }
        // Trusted peer/session inputs are selected before resolving any
        // product root.
        if !sid.starts_with("S-1-5-21-")
            || !sid
                .bytes()
                .all(|b| b.is_ascii_digit() || b"S-".contains(&b))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if capture == Capture::View {
            return open(true);
        }
        kept.take();
        let storage = open(false)?;
        *kept = Some((sid.to_owned(), storage.clone()));
        Ok(storage)
    }
}

impl Runtime {
    /// Installs the view of the console user's saved settings for a status no
    /// request has given a policy yet (`ReadSource::current_policy`).
    pub(in super::super) fn retain_saved_view(&self, mailbox: &MailboxSource) {
        let MailboxSource::Reader(reader) = mailbox else {
            return;
        };
        let runtime = self.clone();
        let custody = reader.custody();
        reader.retain_saved_view(Rc::new(move |base| {
            verify_retained_failure(&runtime.fatal)?;
            match runtime.console_pair() {
                Some((sid, session)) => {
                    runtime.project_saved_view(base, &sid, session, custody.clone())
                }
                None => Ok(base),
            }
        }));
    }

    /// The signed-in user of the console session, locked or not.
    fn console_pair(&self) -> Option<(String, u32)> {
        #[cfg(any(
            feature = "service-profile-triggers-v1",
            feature = "service-keyboard-driver-mode-v1",
            feature = "service-one-shot-laptop-controls-v1"
        ))]
        return self.console.get().and_then(|read| read());
        #[cfg(not(any(
            feature = "service-profile-triggers-v1",
            feature = "service-keyboard-driver-mode-v1",
            feature = "service-one-shot-laptop-controls-v1"
        )))]
        None
    }

    /// `base` with the saved settings of the console user, or of the pair
    /// that last had a request where Windows names none. A store that cannot
    /// be read leaves `base`, which shows the defaults.
    pub(in super::super) fn project_saved_view(
        &self,
        base: Snapshot,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<Snapshot> {
        let (sid, session) = self
            .console_pair()
            .unwrap_or_else(|| (sid.to_owned(), session));
        let projected = self
            .saved_view(&sid, session, custody)
            .and_then(|store| self.project_saved(base.clone(), &store, &sid, session));
        match projected {
            Err(error) if is_fatal_admission(&error) => Err(error),
            Err(_) => Ok(base),
            projected => projected,
        }
    }

    /// The store of `Capture::View`. Another user's store that still owes the
    /// device something does not matter here: this neither evicts nor uses it.
    fn saved_view(
        &self,
        sid: &str,
        session: u32,
        custody: Arc<dyn ReadCustody>,
    ) -> io::Result<Arc<Storage>> {
        let (storage, fresh) = (self.factory)(sid, session, custody, Capture::View)?;
        fresh.verify_health()?;
        Ok(storage)
    }

    /// `base` with every member `store` holds for its user, and none a device
    /// or power reading decides. It keeps the write block `base` carries, and
    /// is bound to the user, so another user's status is redacted as an
    /// admitted one is.
    pub(in super::super) fn project_saved(
        &self,
        base: Snapshot,
        store: &Storage,
        sid: &str,
        session: u32,
    ) -> io::Result<Snapshot> {
        // The class the status itself shows. Reading at it retires nothing
        // (`thermal_storage::live`), so it needs no fresh power evidence.
        let query = base.thermal_power_source();
        let value = store.current_override(query)?;
        let layer = store.profile_layer(&self.foreground(sid, session))?;
        let profile = layer.at(query)?;
        let desired = store.desired(query, profile.as_ref())?;
        // Convergence is paused whatever the class: beside a controller for
        // that reason, and otherwise because no power reading is admitted. A
        // settled class could nominate a repair here.
        #[cfg(feature = "service-profile-triggers-v1")]
        let convergence = {
            let class = if base.names_potential_controllers() {
                query
            } else {
                UNKNOWN_POWER
            };
            self.thermal_convergence(&base, store, sid, session, class, None)?
        };
        let projected = base
            .thermal_profiles(store.profiles()?)?
            .thermal_intent(
                value.as_ref(),
                desired.map(|(destination, _)| destination),
                "Saved settings are shown. Changes to the laptop are paused.",
                None,
            )
            .thermal_provenance(desired.map(|(_, source)| source))
            .fan_intent(
                store.current_fan_override(query)?.as_ref(),
                store.desired_fan(query, profile.as_ref())?,
                query,
                "Saved settings are shown. Changes to the laptop are paused.",
            )
            .showing_saved_settings();
        #[cfg(feature = "service-profile-triggers-v1")]
        let projected = projected.with_thermal_convergence(convergence);
        #[cfg(feature = "service-fan-stop-v1")]
        let projected = self.project_fan_stop_read_only(projected, store, sid, session)?;
        #[cfg(feature = "service-lighting-v1")]
        let projected =
            projected.lighting_intent(store.verified_lighting_override(query)?.as_ref());
        #[cfg(feature = "service-lighting-policy-v1")]
        let projected = self.project_lighting_preferences(projected, store)?;
        #[cfg(feature = "service-firmware-override-v1")]
        let projected = projected.with_allow_untested_firmware(|| {
            Ok(store.saved_preferences()?.allow_untested_firmware)
        })?;
        Ok(self
            .project_saved_battery(projected, store)?
            .waiting_fan_override(store.waiting_curve(query)?)
            .with_active_application(
                layer.active_application(),
                profile
                    .map(|profile| profile.laptop_behavior)
                    .unwrap_or_default(),
            )?
            .bind_private_user(sid))
    }

    /// The saved charge limit and protection, and the temporary ones, at the
    /// class the status shows. External power no reading has classified shows
    /// the class the last battery request read, or plugged in. The Battery
    /// family of an admitted battery request replaces this
    /// (`retain_battery_view`).
    pub(super) fn project_saved_battery(
        &self,
        projected: Snapshot,
        store: &Storage,
    ) -> io::Result<Snapshot> {
        let source = match projected.thermal_power_source() {
            class @ 0..=2 => class as u8,
            _ => match self.battery_source.load(Ordering::Acquire) {
                class @ (0 | 2) => class,
                _ => 0,
            },
        };
        let (desired, limit, protection) = store.saved_battery(source)?;
        Ok(projected
            .saved_battery_settings(desired)
            .with_battery_overrides(limit, protection))
    }
}
