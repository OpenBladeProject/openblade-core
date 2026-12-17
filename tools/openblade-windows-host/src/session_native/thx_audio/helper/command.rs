//! Managed `ThxAudioHelperCommand` for reads, inside the helper process:
//! fresh full admission per request, the registered runtime identity, the
//! complete first read of both endpoints for each V4 runtime identity (the
//! recovered 1621 pairing check, with no build selector), and the typed
//! `ReadState` over the vendor client's bounded JSON values.
//!
//! A runtime identity change (a driver update mid-session) refuses the
//! request and ends the helper, so no stale registration or read survives
//! it; the next helper registers afresh.
use super::super::{
    admission::{Admission, AdmissionSource},
    profiles,
    wire::{
        Availability, Endpoint, Enhancement, EqualizerBand, FeatureAccess, NATIVE_BANDS,
        PRESET_IDS, Preset, State, Status,
    },
};
use super::{MAXIMUM_LINE, ReadLine, ResponseLine, VERSION, vendor_json};
use std::io::{self, BufRead, Write};

const PRESET_GROUP: &str = "profile_presets";
const SPATIAL: &str = "spatial_enabled";
const EQUALIZER: &str = "eq_enabled";
const NORMALIZATION_ENABLED: &str = "volume_leveling_enabled";
const NORMALIZATION_LEVEL: &str = "volume_leveling_level";
const VOICE_CLARITY_ENABLED: &str = "voice_clarity_enabled";
const VOICE_CLARITY_LEVEL: &str = "voice_clarity_level";
/// Managed `LogicalToNativePreset` and `PresetDisplayNames`, in order.
const PRESETS: [(&str, &str, &str); 6] = [
    ("game", "game", "Game"),
    ("movie", "movie", "Movie"),
    ("music", "music", "Music"),
    ("voice", "podcast", "Voice"),
    ("custom", "custom", "Custom"),
    ("default", "default", "Default"),
];

/// The vendor client's read calls (managed `IThxAudioNativeAdapter`). An
/// error is the managed exception type name. Stage 1 declares no setter.
pub(crate) trait Vendor {
    fn add_device(&mut self, device: &str) -> Result<bool, &'static str>;
    fn check_status(&mut self, device: &str) -> Result<bool, &'static str>;
    fn remove_device(&mut self, device: &str) -> Result<bool, &'static str>;
    fn get_property(&mut self, device: &str, property: &str) -> Result<String, &'static str>;
    fn get_preset_list(&mut self, device: &str, group: &str) -> Result<String, &'static str>;
    fn get_selected_preset(&mut self, device: &str, group: &str) -> Result<String, &'static str>;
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
    fn of(admission: &Admission) -> Option<Self> {
        let profile = admission.profile?;
        Some(Self {
            product_id: profile.product_id,
            model_number: profile.model_number,
            requires_endpoint_probe: admission.requires_endpoint_probe,
            driver_stack_identity: admission.driver_stack_identity.clone(),
        })
    }
}

pub(crate) struct Command<'a, A, V, L, E> {
    admission: &'a A,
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

fn failed(error: &str) -> ResponseLine {
    ResponseLine::new(Status::Failed, Availability::Available, Some(error.into()))
}

fn unavailable(availability: Availability, error: &str) -> ResponseLine {
    ResponseLine::new(Status::Unavailable, availability, Some(error.into()))
}

impl<'a, A, V, L, E> Command<'a, A, V, L, E>
where
    A: AdmissionSource,
    V: Vendor,
    L: FnMut() -> Result<V, &'static str>,
    E: FnMut(&str, Endpoint) -> Option<bool>,
{
    /// `load` verifies and loads the vendor client when the first read needs
    /// it; discovery and refused requests never call it. `system_effects`
    /// runs once per successful read, for the requested endpoint only.
    pub(crate) fn new(admission: &'a A, load: L, system_effects: E) -> Self {
        Self {
            admission,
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
            let response = match serde_json::from_slice::<ReadLine>(&line) {
                Ok(request) if request.version == VERSION => self.execute(request.endpoint),
                _ => ResponseLine::new(
                    Status::Failed,
                    Availability::ComponentsUnavailable,
                    Some("THX helper failed: InvalidDataException.".into()),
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

    /// Managed `Execute` for a read request.
    pub(crate) fn execute(&mut self, endpoint: Endpoint) -> ResponseLine {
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
        let Some(identity) = Identity::of(&current) else {
            return unavailable(
                Availability::ComponentsUnavailable,
                "The THX product identity is unverified.",
            );
        };
        if current.driver_stack_identity.is_empty() {
            return unavailable(
                Availability::ComponentsUnavailable,
                "The THX driver stack identity is unavailable.",
            );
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
        match self.read(&current, &identity, endpoint) {
            Ok(response) => response,
            Err(name) => failed(&format!("THX state could not be read: {name}.")),
        }
    }

    fn read(
        &mut self,
        current: &Admission,
        identity: &Identity,
        endpoint: Endpoint,
    ) -> Result<ResponseLine, &'static str> {
        let probe = current.requires_endpoint_probe
            && self.probed_stack_identity.as_deref() != Some(&current.driver_stack_identity);
        let endpoints: &[Endpoint] = if probe {
            &Endpoint::ALL
        } else {
            std::slice::from_ref(&endpoint)
        };
        let mut requested = None;
        for probed in endpoints {
            let Some(device) = self.register(identity, *probed)? else {
                return Ok(failed("The THX device could not be registered."));
            };
            let vendor = self.vendor.as_mut().expect("the vendor client is loaded");
            if !vendor.check_status(&device)? {
                return Ok(failed("The THX service is not ready."));
            }
            let state = read_state(
                vendor,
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
        let mut response = ResponseLine::new(
            Status::Succeeded,
            if current.mutation_allowed {
                Availability::Available
            } else {
                Availability::AvailableReadOnly
            },
            None,
        );
        let mut state = requested.ok_or(vendor_json::INVALID)?;
        // Explicit reads only, after the vendor reads, as managed.
        state.system_effects_disabled = (self.system_effects)(identity.product_id, endpoint);
        response.state = Some(state);
        Ok(response)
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
        let vendor = self.vendor.as_mut().expect("the vendor client is loaded");
        if !vendor.add_device(&device)? {
            return Ok(None);
        }
        self.registered_devices.push((endpoint, device.clone()));
        self.registered_identity = Some(identity.clone());
        Ok(Some(device))
    }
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

/// Managed `ReadState`.
pub(super) fn read_state(
    vendor: &mut impl Vendor,
    device: &str,
    endpoint: Endpoint,
    model_number: &str,
    mutation_allowed: bool,
) -> Result<State, &'static str> {
    let spatial = vendor_json::boolean(&vendor.get_property(device, SPATIAL)?)?;
    let equalizer = vendor_json::boolean(&vendor.get_property(device, EQUALIZER)?)?;
    let vendor_presets = vendor_json::preset_ids(&vendor.get_preset_list(device, PRESET_GROUP)?)?;
    let selected_native =
        vendor_json::selected_preset(&vendor.get_selected_preset(device, PRESET_GROUP)?)?;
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
    let mut gains = Vec::with_capacity(NATIVE_BANDS.len());
    for band in 1..=NATIVE_BANDS.len() {
        gains.push(vendor_json::float(
            &vendor.get_property(device, &format!("eq_band_{band}_gain_db"))?,
            -12.0,
            12.0,
        )?);
    }
    let first_visible = if endpoint == Endpoint::Speakers && model_number == "RZ09-0581" {
        3
    } else {
        0
    };
    let equalizer_bands = gains
        .into_iter()
        .zip(NATIVE_BANDS)
        .skip(first_visible)
        .map(|(gain_db, frequency_hz)| EqualizerBand {
            frequency_hz,
            gain_db,
        })
        .collect();
    let sound_normalization = if endpoint == Endpoint::Speakers {
        Some(enhancement(
            vendor,
            device,
            NORMALIZATION_ENABLED,
            NORMALIZATION_LEVEL,
        )?)
    } else {
        None
    };
    let voice_clarity = enhancement(vendor, device, VOICE_CLARITY_ENABLED, VOICE_CLARITY_LEVEL)?;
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
        // Factory curves are published only where writes are admitted.
        factory_preset_curves: Vec::new(),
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
        // The Windows-effects observation is not served in stage 1.
        system_effects_disabled: None,
    })
}

/// Managed `ReadEnhancement`: the 0..1 level as a percent rounded away from
/// zero.
fn enhancement(
    vendor: &mut impl Vendor,
    device: &str,
    enabled: &str,
    level: &str,
) -> Result<Enhancement, &'static str> {
    let enabled = vendor_json::boolean(&vendor.get_property(device, enabled)?)?;
    let level = vendor_json::float(&vendor.get_property(device, level)?, 0.0, 1.0)?;
    Ok(Enhancement {
        enabled,
        level_percent: (level * 100.0).round() as i32,
    })
}

#[cfg(test)]
mod tests;
