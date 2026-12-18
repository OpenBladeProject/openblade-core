//! Managed `ThxAudioHelperCommand`, inside the helper process: fresh full
//! admission per request, the registered runtime identity, the complete
//! first read of both endpoints for each V4 runtime identity (the recovered
//! 1621 pairing check, with no build selector), the typed `ReadState` over
//! the vendor client's bounded JSON values, and the typed writes.
//!
//! A write needs a writable admission, this helper's both-endpoint read of
//! the same stack identity, and a second fresh admission of the same model
//! and stack immediately before its first possible submission, after which
//! it reads the full state once more. From then on every fault is
//! indeterminate, and every non-success ends the helper: nothing is retried
//! and no alternate sequence is tried. The readback must show what was
//! requested.
//!
//! A runtime identity change (a driver update mid-session) refuses the
//! request and ends the helper, so no stale registration or read survives
//! it; the next helper registers afresh.
//!
//! An admitted legacy 2.6.5 profile goes to [`legacy::Command`] before any
//! V4 check, as managed routes it, and never loads the V4 client.
use super::super::{
    admission::{Admission, AdmissionSource, Backend},
    profiles,
    wire::{
        ApplicationMode, Availability, Endpoint, Enhancement, EnhancementKind, EqualizerBand,
        FeatureAccess, NATIVE_BANDS, PRESET_IDS, Preset, State, Status,
    },
};
use super::{HelperRequest, MAXIMUM_LINE, ResponseLine, SPATIAL, curves, legacy, vendor_json};
use std::io::{self, BufRead, Write};

const PRESET_GROUP: &str = "profile_presets";
const NORMALIZATION_ENABLED: &str = "volume_leveling_enabled";
const NORMALIZATION_LEVEL: &str = "volume_leveling_level";
const VOICE_CLARITY_ENABLED: &str = "voice_clarity_enabled";
const VOICE_CLARITY_LEVEL: &str = "voice_clarity_level";
/// The property type a numeric value is set with; switches carry none.
const FLOAT: &str = "Float";
/// Managed `LogicalToNativePreset` and `PresetDisplayNames`, in order.
const PRESETS: [(&str, &str, &str); 6] = [
    ("game", "game", "Game"),
    ("movie", "movie", "Movie"),
    ("music", "music", "Music"),
    ("voice", "podcast", "Voice"),
    ("custom", "custom", "Custom"),
    ("default", "default", "Default"),
];
/// Managed `Execute`'s exact V4 `(productId, modelNumber)` tuples.
const V4_PRODUCTS: [(&str, &str); 3] = [
    ("rznb12", "RZ09-0581"),
    ("rznb11", "RZ09-0528"),
    ("rznb11", "RZ09-0530"),
];

const WRITE_VALIDATION: &str = "This THX stack requires model-specific write validation.";
const UNKNOWN_PRESET: &str = "The preset ID was not returned by the current THX device.";

/// The vendor client's calls (managed `IThxAudioNativeAdapter`). An error
/// is the managed exception type name. A setter's `false` is the client's
/// refusal; any fault once a setter was called may follow a submission.
pub(crate) trait Vendor {
    fn add_device(&mut self, device: &str) -> Result<bool, &'static str>;
    fn check_status(&mut self, device: &str) -> Result<bool, &'static str>;
    fn remove_device(&mut self, device: &str) -> Result<bool, &'static str>;
    fn get_property(&mut self, device: &str, property: &str) -> Result<String, &'static str>;
    /// `value` is JSON text; `property_type` is `None` for a switch.
    fn set_property(
        &mut self,
        device: &str,
        property: &str,
        value: &str,
        property_type: Option<&str>,
    ) -> Result<bool, &'static str>;
    fn get_preset_list(&mut self, device: &str, group: &str) -> Result<String, &'static str>;
    fn get_selected_preset(&mut self, device: &str, group: &str) -> Result<String, &'static str>;
    fn select_preset(
        &mut self,
        device: &str,
        group: &str,
        preset: &str,
    ) -> Result<bool, &'static str>;
}

/// Managed `registeredIdentity`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    product_id: &'static str,
    model_number: &'static str,
    requires_endpoint_probe: bool,
    driver_stack_identity: String,
}

impl Identity {
    /// The admitted profile's identity, only for one of managed's exact V4
    /// product tuples: the V4 client never registers a device for another
    /// profile.
    fn of(admission: &Admission) -> Option<Self> {
        let profile = admission
            .profile
            .filter(|profile| V4_PRODUCTS.contains(&(profile.product_id, profile.model_number)))?;
        Some(Self {
            product_id: profile.product_id,
            model_number: profile.model_number,
            requires_endpoint_probe: admission.requires_endpoint_probe,
            driver_stack_identity: admission.driver_stack_identity.clone(),
        })
    }
}

/// What a write's setter sequence ended with.
#[derive(Debug, PartialEq, Eq)]
enum Submitted {
    /// Every needed setter accepted, or none was needed.
    Accepted,
    /// A setter returned `false`; the sequence stopped there.
    NotAcknowledged,
    /// Managed `UnknownPresetException`: refused before any setter.
    UnknownPreset,
}

fn acknowledged(accepted: bool) -> Submitted {
    if accepted {
        Submitted::Accepted
    } else {
        Submitted::NotAcknowledged
    }
}

pub(crate) struct Command<'a, A, V, L, E, B> {
    admission: &'a A,
    /// Managed `legacy`: the legacy COM backend's command.
    legacy: legacy::Command<B>,
    load: L,
    /// Managed `readSystemEffectsDisabled`: an advisory observation for a
    /// product and endpoint, `None` when it cannot be made.
    system_effects: E,
    vendor: Option<V>,
    /// Registered devices in registration order, which managed also
    /// unregisters them in.
    registered_devices: Vec<(Endpoint, String)>,
    registered_identity: Option<Identity>,
    probed_stack_identity: Option<String>,
}

fn response(status: Status, availability: Availability, error: &str) -> ResponseLine {
    ResponseLine::new(status, availability, Some(error.into()))
}

fn failed(error: &str) -> ResponseLine {
    response(Status::Failed, Availability::Available, error)
}

fn unavailable(availability: Availability, error: &str) -> ResponseLine {
    response(Status::Unavailable, availability, error)
}

fn indeterminate(error: &str) -> ResponseLine {
    response(Status::Indeterminate, Availability::Available, error)
}

/// A fault once a setter may have run.
fn readback_failed(name: &str) -> ResponseLine {
    indeterminate(&format!("THX mutation readback failed: {name}."))
}

fn succeeded(mutation_allowed: bool, state: State) -> ResponseLine {
    let mut response = ResponseLine::new(
        Status::Succeeded,
        if mutation_allowed {
            Availability::Available
        } else {
            Availability::AvailableReadOnly
        },
        None,
    );
    response.state = Some(state);
    response
}

impl<'a, A, V, L, E, B> Command<'a, A, V, L, E, B>
where
    A: AdmissionSource,
    V: Vendor,
    L: FnMut() -> Result<V, &'static str>,
    E: FnMut(&str, Endpoint) -> Option<bool>,
    B: legacy::Backend,
{
    /// `load` verifies and loads the vendor client when the first request
    /// needs it; refused requests never call it. `system_effects` runs once
    /// per successful read, for the requested endpoint only, and never after
    /// a write. `legacy` serves an admitted legacy profile.
    pub(crate) fn new(admission: &'a A, load: L, system_effects: E, legacy: B) -> Self {
        Self {
            admission,
            legacy: legacy::Command::new(legacy),
            load,
            system_effects,
            vendor: None,
            registered_devices: Vec::with_capacity(Endpoint::ALL.len()),
            registered_identity: None,
            probed_stack_identity: None,
        }
    }

    /// Managed `RunAsync`: one response per request line, ending at EOF or
    /// after the first non-success. Devices are unregistered on the way out.
    pub(crate) fn run(
        &mut self,
        input: &mut impl BufRead,
        output: &mut impl Write,
    ) -> io::Result<()> {
        let result = self.serve(input, output);
        self.shutdown();
        result
    }

    fn serve(&mut self, input: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
        loop {
            let Some(line) = read_line(input)? else {
                return Ok(());
            };
            let response = match HelperRequest::parse(&line) {
                Ok(request) => self.execute(&request),
                Err(exception) => ResponseLine::new(
                    Status::Failed,
                    Availability::ComponentsUnavailable,
                    Some(format!("THX helper failed: {exception}.")),
                ),
            };
            let mut bytes = serde_json::to_vec(&response).map_err(io::Error::other)?;
            if bytes.len() > MAXIMUM_LINE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "The THX helper response exceeds 64 KiB.",
                ));
            }
            bytes.push(b'\n');
            output.write_all(&bytes)?;
            output.flush()?;
            if response.status != Status::Succeeded {
                // Do not reuse a connection after failed admission or an
                // uncertain native result. The parent confirms the exit.
                return Ok(());
            }
        }
    }

    /// Cleanup changes no setting and never retries.
    fn shutdown(&mut self) {
        if let Some(vendor) = &mut self.vendor {
            for (_, device) in &self.registered_devices {
                let _ = vendor.remove_device(device);
            }
        }
        self.registered_devices.clear();
    }

    /// Managed `Execute`, in its order.
    pub(crate) fn execute(&mut self, request: &HelperRequest) -> ResponseLine {
        let current = self.admission.check();
        if !current.is_available() {
            return unavailable(
                current.availability,
                current
                    .error
                    .as_deref()
                    .unwrap_or("THX audio is unavailable."),
            );
        }
        if let Some(profile) = current
            .profile
            .filter(|profile| profile.backend == Backend::Legacy265)
        {
            // The legacy COM service has a different endpoint and setting
            // contract; it never reaches the V4 client.
            return self
                .legacy
                .execute(self.admission, request, &current, profile);
        }
        let Some(identity) = Identity::of(&current) else {
            return unavailable(
                Availability::ComponentsUnavailable,
                "The THX product identity is unverified.",
            );
        };
        if request.is_mutation() && !current.mutation_allowed {
            return unavailable(Availability::AvailableReadOnly, WRITE_VALIDATION);
        }
        if current.driver_stack_identity.is_empty() {
            return unavailable(
                Availability::ComponentsUnavailable,
                "The THX driver stack identity is unavailable.",
            );
        }
        if let HelperRequest::SelectPreset {
            gains_db, endpoint, ..
        } = request
            && gains_db.len()
                != NATIVE_BANDS.len() - first_visible_band(*endpoint, identity.model_number)
        {
            return failed("The EQ vector does not match this model and endpoint.");
        }
        if self
            .registered_identity
            .as_ref()
            .is_some_and(|registered| registered != &identity)
        {
            self.probed_stack_identity = None;
            return unavailable(
                Availability::ComponentsUnavailable,
                "The THX device or driver stack identity changed. Connect again before controlling audio.",
            );
        }
        let probe = current.requires_endpoint_probe
            && self.probed_stack_identity.as_deref() != Some(&current.driver_stack_identity);
        if request.is_mutation() && probe {
            return unavailable(
                Availability::AvailableReadOnly,
                "Read both THX endpoints before controlling this driver stack.",
            );
        }
        if self.vendor.is_none() {
            match (self.load)() {
                Ok(vendor) => self.vendor = Some(vendor),
                Err(name) => {
                    return ResponseLine::new(
                        Status::Failed,
                        Availability::ComponentsUnavailable,
                        Some(format!("THX helper failed: {name}.")),
                    );
                }
            }
        }
        let response = if request.is_mutation() {
            self.mutate(&current, &identity, request)
        } else {
            self.read(&current, &identity, request.endpoint(), probe)
        };
        response.unwrap_or_else(|name| failed(&format!("THX state could not be read: {name}.")))
    }

    /// Managed `Execute` for a read: both endpoints when the stack identity
    /// was not yet probed, else the requested one.
    fn read(
        &mut self,
        current: &Admission,
        identity: &Identity,
        endpoint: Endpoint,
        probe: bool,
    ) -> Result<ResponseLine, &'static str> {
        let endpoints: &[Endpoint] = if probe {
            &Endpoint::ALL
        } else {
            std::slice::from_ref(&endpoint)
        };
        let mut requested = None;
        for probed in endpoints {
            let device = match self.ready_device(identity, *probed)? {
                Ok(device) => device,
                Err(refused) => return Ok(refused),
            };
            let state = read_state(
                self.vendor(),
                &device,
                *probed,
                identity.model_number,
                current.mutation_allowed,
            )?;
            if *probed == endpoint {
                requested = Some(state);
            }
        }
        if probe {
            self.probed_stack_identity = Some(current.driver_stack_identity.clone());
        }
        let mut state = requested.ok_or(vendor_json::INVALID)?;
        // Explicit reads only, after the vendor reads, as managed.
        state.system_effects_disabled = (self.system_effects)(identity.product_id, endpoint);
        Ok(succeeded(current.mutation_allowed, state))
    }

    /// Managed `Execute` for a write: registration and service status, the
    /// second admission and the pre-write read, all of which submit nothing
    /// (their faults are the caller's "could not be read" failure); then
    /// the setter sequence and its readback, whose faults are indeterminate.
    fn mutate(
        &mut self,
        current: &Admission,
        identity: &Identity,
        request: &HelperRequest,
    ) -> Result<ResponseLine, &'static str> {
        let endpoint = request.endpoint();
        let device = match self.ready_device(identity, endpoint)? {
            Ok(device) => device,
            Err(refused) => return Ok(refused),
        };
        // Registration and service status are not write admission. Recheck
        // the exact host, controller state, bound package identity and
        // writable profile immediately before the first possible write.
        let fresh = self.admission.check();
        if !fresh.is_available()
            || !fresh.mutation_allowed
            || fresh.profile != current.profile
            || fresh.driver_stack_identity != current.driver_stack_identity
        {
            return Ok(unavailable(
                fresh.availability,
                fresh
                    .error
                    .as_deref()
                    .unwrap_or("THX write admission changed."),
            ));
        }
        let vendor = self.vendor();
        read_state(vendor, &device, endpoint, identity.model_number, true)?;
        // From here a write may have been submitted: every fault is
        // indeterminate.
        let submitted = match submit(vendor, &device, request) {
            Ok(submitted) => submitted,
            Err(name) => return Ok(readback_failed(name)),
        };
        match submitted {
            Submitted::Accepted => (),
            Submitted::NotAcknowledged => {
                return Ok(indeterminate("The THX mutation was not acknowledged."));
            }
            Submitted::UnknownPreset => return Ok(failed(UNKNOWN_PRESET)),
        }
        // No advisory call runs after a possible native write.
        Ok(
            match read_state(vendor, &device, endpoint, identity.model_number, true) {
                Ok(state) if request.matches(&state) => succeeded(true, state),
                Ok(_) => indeterminate("The THX mutation could not be confirmed by readback."),
                Err(name) => readback_failed(name),
            },
        )
    }

    fn vendor(&mut self) -> &mut V {
        self.vendor.as_mut().expect("the vendor client is loaded")
    }

    /// The endpoint's registered device once its service reports ready, or
    /// managed's refusal.
    fn ready_device(
        &mut self,
        identity: &Identity,
        endpoint: Endpoint,
    ) -> Result<Result<String, ResponseLine>, &'static str> {
        let Some(device) = self.register(identity, endpoint)? else {
            return Ok(Err(failed("The THX device could not be registered.")));
        };
        if !self.vendor().check_status(&device)? {
            return Ok(Err(failed("The THX service is not ready.")));
        }
        Ok(Ok(device))
    }

    /// Managed `GetOrRegisterDevice`: each typed endpoint once per helper.
    fn register(
        &mut self,
        identity: &Identity,
        endpoint: Endpoint,
    ) -> Result<Option<String>, &'static str> {
        if let Some((_, device)) = self
            .registered_devices
            .iter()
            .find(|(registered, _)| *registered == endpoint)
        {
            return Ok(Some(device.clone()));
        }
        // Managed serializes an anonymous object: `productId`, then
        // `endpointId`, in that order. Both values are fixed identifiers.
        let device = format!(
            r#"{{"productId":{},"endpointId":{}}}"#,
            serde_json::Value::from(identity.product_id),
            serde_json::Value::from(endpoint.vendor_id()),
        );
        if !self.vendor().add_device(&device)? {
            return Ok(None);
        }
        self.registered_devices.push((endpoint, device.clone()));
        self.registered_identity = Some(identity.clone());
        Ok(Some(device))
    }
}

/// Managed's setter switch, `ApplyEqualizerPreset`, `SetEnhancement` and
/// `ApplyApplicationProfile`. A setter is called only where the current
/// value differs, except the two switches, which managed always sets.
fn submit(
    vendor: &mut impl Vendor,
    device: &str,
    request: &HelperRequest,
) -> Result<Submitted, &'static str> {
    match request {
        HelperRequest::Read { .. } => Ok(Submitted::Accepted),
        HelperRequest::SetProperty {
            property_id, value, ..
        } => Ok(acknowledged(vendor.set_property(
            device,
            property_id,
            switch(*value),
            None,
        )?)),
        HelperRequest::SelectPreset {
            preset_id,
            gains_db,
            ..
        } => select_preset(vendor, device, preset_id, gains_db),
        HelperRequest::SetEnhancement {
            kind,
            enabled,
            level_percent,
            ..
        } => set_enhancement(vendor, device, *kind, *enabled, *level_percent),
        HelperRequest::ApplyApplicationProfile {
            executable_name,
            mode,
            ..
        } => apply_application_profile(vendor, device, executable_name, *mode),
    }
}

fn switch(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

/// Whether the vendor's preset list offers `native`.
fn listed(vendor: &mut impl Vendor, device: &str, native: &str) -> Result<bool, &'static str> {
    let presets = vendor_json::preset_ids(&vendor.get_preset_list(device, PRESET_GROUP)?)?;
    Ok(presets.iter().any(|preset| preset == native))
}

fn selected(vendor: &mut impl Vendor, device: &str) -> Result<Option<String>, &'static str> {
    vendor_json::selected_preset(&vendor.get_selected_preset(device, PRESET_GROUP)?)
}

/// Managed `ApplyEqualizerPreset`: nothing when the preset and every band
/// already match, else the preset if it differs and then all ten bands.
/// RZ09-0581's seven speaker gains follow three zero bands; `execute`
/// admitted the count.
fn select_preset(
    vendor: &mut impl Vendor,
    device: &str,
    preset_id: &str,
    gains_db: &[f64],
) -> Result<Submitted, &'static str> {
    let Some(native) = native_preset(preset_id) else {
        return Ok(Submitted::UnknownPreset);
    };
    if !listed(vendor, device, native)? {
        return Ok(Submitted::UnknownPreset);
    }
    let is_selected = selected(vendor, device)?.as_deref() == Some(native);
    let requested: Vec<f64> = std::iter::repeat_n(0.0, NATIVE_BANDS.len() - gains_db.len())
        .chain(gains_db.iter().copied())
        .collect();
    let gains_match = native_gains(vendor, device)?
        .iter()
        .zip(&requested)
        .all(|(current, requested)| (current - requested).abs() <= 0.0001);
    if is_selected && gains_match {
        return Ok(Submitted::Accepted);
    }
    if !is_selected && !vendor.select_preset(device, PRESET_GROUP, native)? {
        return Ok(Submitted::NotAcknowledged);
    }
    for (band, gain) in requested.iter().enumerate() {
        let property = format!("eq_band_{}_gain_db", band + 1);
        if !vendor.set_property(device, &property, &vendor_json::number(*gain), Some(FLOAT))? {
            return Ok(Submitted::NotAcknowledged);
        }
    }
    Ok(Submitted::Accepted)
}

/// Managed `SetEnhancement`: the switch if it differs, then a requested
/// level when enabling, if it differs by more than 1e-6.
fn set_enhancement(
    vendor: &mut impl Vendor,
    device: &str,
    kind: EnhancementKind,
    enabled: bool,
    level_percent: Option<i32>,
) -> Result<Submitted, &'static str> {
    let (enabled_property, level_property) = enhancement_properties(kind);
    let current_enabled = vendor_json::boolean(&vendor.get_property(device, enabled_property)?)?;
    let current_level =
        vendor_json::float(&vendor.get_property(device, level_property)?, 0.0, 1.0)?;
    if current_enabled != enabled
        && !vendor.set_property(device, enabled_property, switch(enabled), None)?
    {
        return Ok(Submitted::NotAcknowledged);
    }
    if enabled && let Some(percent) = level_percent {
        let level = f64::from(percent) / 100.0;
        if (current_level - level).abs() > 0.000001
            && !vendor.set_property(
                device,
                level_property,
                &vendor_json::number(level),
                Some(FLOAT),
            )?
        {
            return Ok(Submitted::NotAcknowledged);
        }
    }
    Ok(Submitted::Accepted)
}

/// Managed `ApplyApplicationProfile`: spatial audio on if it is off, then
/// the catalog preset if it is not already selected.
fn apply_application_profile(
    vendor: &mut impl Vendor,
    device: &str,
    executable_name: &str,
    mode: ApplicationMode,
) -> Result<Submitted, &'static str> {
    let Some(native) = profiles::resolve(executable_name, mode) else {
        return Ok(Submitted::UnknownPreset);
    };
    if !listed(vendor, device, native)? {
        return Ok(Submitted::UnknownPreset);
    }
    if !vendor_json::boolean(&vendor.get_property(device, SPATIAL)?)?
        && !vendor.set_property(device, SPATIAL, "true", None)?
    {
        return Ok(Submitted::NotAcknowledged);
    }
    if selected(vendor, device)?.as_deref() == Some(native) {
        return Ok(Submitted::Accepted);
    }
    Ok(acknowledged(vendor.select_preset(
        device,
        PRESET_GROUP,
        native,
    )?))
}

fn native_preset(logical: &str) -> Option<&'static str> {
    PRESETS
        .iter()
        .find(|(id, _, _)| *id == logical)
        .map(|(_, native, _)| *native)
}

fn enhancement_properties(kind: EnhancementKind) -> (&'static str, &'static str) {
    match kind {
        EnhancementKind::SoundNormalization => (NORMALIZATION_ENABLED, NORMALIZATION_LEVEL),
        EnhancementKind::VoiceClarity => (VOICE_CLARITY_ENABLED, VOICE_CLARITY_LEVEL),
    }
}

/// RZ09-0581's speakers show and take bands 4 to 10; every other output
/// all ten.
fn first_visible_band(endpoint: Endpoint, model_number: &str) -> usize {
    if endpoint == Endpoint::Speakers && model_number == "RZ09-0581" {
        3
    } else {
        0
    }
}

/// Managed `ReadNativeGains`: all ten bands, each within 12 dB.
fn native_gains(vendor: &mut impl Vendor, device: &str) -> Result<Vec<f64>, &'static str> {
    (1..=NATIVE_BANDS.len())
        .map(|band| {
            vendor_json::float(
                &vendor.get_property(device, &format!("eq_band_{band}_gain_db"))?,
                -12.0,
                12.0,
            )
        })
        .collect()
}

/// Managed `ReadBoundedLineAsync` over bytes: a line without its `\r\n`,
/// `None` at a clean EOF, and an error past 64 KiB.
fn read_line(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = io::Read::take(&mut *input, MAXIMUM_LINE as u64 + 1).read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    } else if line.len() > MAXIMUM_LINE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The THX helper message exceeds 64 KiB.",
        ));
    }
    Ok(Some(line))
}

/// Managed `ReadState`. Factory curves and application profiles are
/// offered only where writes are admitted.
pub(super) fn read_state(
    vendor: &mut impl Vendor,
    device: &str,
    endpoint: Endpoint,
    model_number: &str,
    mutation_allowed: bool,
) -> Result<State, &'static str> {
    let spatial = vendor_json::boolean(&vendor.get_property(device, SPATIAL)?)?;
    let equalizer = vendor_json::boolean(&vendor.get_property(device, super::EQUALIZER)?)?;
    let vendor_presets = vendor_json::preset_ids(&vendor.get_preset_list(device, PRESET_GROUP)?)?;
    let selected_native = selected(vendor, device)?;
    if selected_native
        .as_ref()
        .is_some_and(|selected| !vendor_presets.contains(selected))
    {
        return Err(vendor_json::INVALID);
    }
    let selected = selected_native.as_deref().and_then(|native| {
        PRESETS
            .iter()
            .find(|(_, value, _)| *value == native)
            .map(|(logical, _, _)| (*logical).to_owned())
    });
    let presets = PRESETS
        .iter()
        .filter(|(_, native, _)| vendor_presets.iter().any(|value| value == native))
        .map(|(id, _, name)| Preset {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
        })
        .collect();
    debug_assert!(PRESETS.iter().all(|(id, _, _)| PRESET_IDS.contains(id)));
    let equalizer_bands = native_gains(vendor, device)?
        .into_iter()
        .zip(NATIVE_BANDS)
        .skip(first_visible_band(endpoint, model_number))
        .map(|(gain_db, frequency_hz)| EqualizerBand {
            frequency_hz,
            gain_db,
        })
        .collect();
    let sound_normalization = if endpoint == Endpoint::Speakers {
        Some(enhancement(
            vendor,
            device,
            EnhancementKind::SoundNormalization,
        )?)
    } else {
        None
    };
    let voice_clarity = enhancement(vendor, device, EnhancementKind::VoiceClarity)?;
    let catalog = profiles::available(&vendor_presets);
    Ok(State {
        endpoint,
        spatial_enabled: spatial,
        equalizer_enabled: equalizer,
        selected_preset_id: selected,
        presets,
        // Managed's default: the current backend reports the switch.
        equalizer: FeatureAccess::Available,
        selected_native_profile_id: selected_native,
        equalizer_bands,
        factory_preset_curves: if mutation_allowed {
            curves::factory(endpoint, model_number)?
        } else {
            Vec::new()
        },
        sound_normalization,
        voice_clarity: Some(voice_clarity),
        application_profiles: if !mutation_allowed {
            FeatureAccess::ObservedOnly
        } else if catalog.is_empty() {
            FeatureAccess::Unavailable
        } else {
            FeatureAccess::Available
        },
        application_profile_catalog: catalog,
        application_automation_paused: false,
        // The caller adds the Windows-effects observation to explicit reads.
        system_effects_disabled: None,
    })
}

/// Managed `ReadEnhancement`: the 0..1 level as a percent rounded away from
/// zero.
fn enhancement(
    vendor: &mut impl Vendor,
    device: &str,
    kind: EnhancementKind,
) -> Result<Enhancement, &'static str> {
    let (enabled, level) = enhancement_properties(kind);
    let enabled = vendor_json::boolean(&vendor.get_property(device, enabled)?)?;
    let level = vendor_json::float(&vendor.get_property(device, level)?, 0.0, 1.0)?;
    Ok(Enhancement {
        enabled,
        level_percent: (level * 100.0).round() as i32,
    })
}

#[cfg(test)]
mod tests;
