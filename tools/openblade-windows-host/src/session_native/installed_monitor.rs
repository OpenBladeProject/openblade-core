//! Installed status/stop supervision with explicitly selected feature endpoints.
#![allow(unsafe_code)]
use super::{
    exit::{Failure, Failure::Denied, classify_run, singleton},
    scm_peer::WindowsInstalledServiceAuthority,
    service_client,
};
use crate::loaded_origin::Origin;
use sha2::{Digest, Sha256};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::Arc,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{CreateEventW, WaitForSingleObject},
};

/// Managed `SessionAgentShutdownEndpoint.ForExecutablePath`: the session
/// event the Agent of this image owns, which its helpers also stop on.
pub(super) fn shutdown_event_name(image: &std::path::Path) -> String {
    let digest = Sha256::digest(image.to_string_lossy().to_uppercase().as_bytes());
    let hash: String = digest[..16].iter().map(|b| format!("{b:02X}")).collect();
    format!("Local\\OpenBlade.SessionAgent.Shutdown.{hash}")
}

pub(super) fn run(
    origin: Arc<Origin>,
    mut restart: super::restart::Registration<super::restart::Windows>,
) -> Result<(), Failure> {
    super::verify_origin(&origin).map_err(Denied)?;
    let name: Vec<u16> = shutdown_event_name(&origin.image)
        .encode_utf16()
        .chain([0])
        .collect();
    // Use the managed path-derived session event. Never adopt a preexisting
    // object as ownership. The handle is held until the status watcher drains.
    let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(Denied(io::Error::last_os_error()));
    }
    let existing =
        (unsafe { GetLastError() } == ERROR_ALREADY_EXISTS).then_some(ERROR_ALREADY_EXISTS as i32);
    let stop = unsafe { OwnedHandle::from_raw_handle(raw) };
    // Managed exits 0 quietly when another Agent owns its stop event.
    singleton(existing)?;
    let authority = WindowsInstalledServiceAuthority::from_agent(origin.clone()).map_err(Denied)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Failure::Fault)?;
    // Set by the stop event alone, so a failure that surfaces while the roles
    // drain after it is reported but never raised as a crash.
    let deliberate = std::cell::Cell::new(false);
    let result = runtime.block_on(async {
        // Display mutation admission retains only the confirmed power source
        // from verified, fresh status on the authenticated subscription. Stop,
        // Origin loss and a finished watcher each retire it permanently, before
        // the feature drains, so no in-flight write can pass its fence after.
        #[cfg(openblade_display_write)]
        let power = super::power_admission::PowerAdmission::default();
        #[cfg(openblade_display_write)]
        let _retire = Retire(power.clone());
        // Managed hands every connected status to the application reporter.
        // The feed keeps the latest profile selection fields; it grants no
        // authority and the reporter never reads status for anything else.
        #[cfg(feature = "agent-application-reporter-v1")]
        let profiles = super::application::ProfileFeed::new();
        // The function-row hook reads Driver mode only from verified, fresh
        // status. A reconnect, a stale status or a lost Origin passes every
        // key through at once; the last two then end the watcher. A changed
        // Service generation or pipe peer ends the watcher without a
        // reconnect, and the role's stop then passes every key through.
        //
        // Fn comes from the Agent's one Fn observer, which the special keys
        // read too; it runs while either role wants it.
        #[cfg(openblade_agent_function_key)]
        let function_key = Arc::new(super::function_key::FunctionKey::default());
        #[cfg(feature = "agent-function-row-v1")]
        let function_row = super::function_row::Admission::observing(function_key.clone());
        // The Razer-driver coordinator's transfer flags, which the function
        // row's journal guard and the Windows-hook SnapTap read.
        #[cfg(any(
            feature = "agent-function-row-v1",
            feature = "agent-snap-tap-windows-v1"
        ))]
        let driver_owner: Option<Arc<super::input_owner::InputOwner>> = {
            #[cfg(feature = "agent-snap-tap-driver-v1")]
            let owner = Some(Arc::default());
            #[cfg(not(feature = "agent-snap-tap-driver-v1"))]
            let owner = None;
            owner
        };
        // The function row's display brightness keys and Fn+R change the panel
        // through the Display endpoint's manual writes, which it publishes
        // here only while it holds the Display pipe.
        #[cfg(openblade_function_row_display)]
        let display_port = Arc::new(super::display_query::DisplayPort::default());
        // Display automation observes the same verified statuses, in order
        // (managed ServiceDisplayAutomationLoop). It resolves each status's
        // display members first and only then lets power admission take it,
        // so a status managed would refuse never admits a write. Its checkpoint is loaded before the
        // first status, as managed constructs the coordinator first.
        #[cfg(feature = "agent-display-automation-v1")]
        let automation = {
            let power = power.clone();
            tokio::task::spawn_blocking(move || super::display_query::Automation::load(power))
                .await
                .map_err(|_| io::Error::other("display recovery load failed"))?
        };
        // Power-mode automation observes the same verified statuses, in order
        // (managed ServicePowerModeAutomationLoop); a reconnect, a stale status
        // or a lost Origin marks it unavailable and cancels its running apply.
        #[cfg(feature = "agent-power-mode-automation-v1")]
        let power_mode = super::power_mode::Automation::new();
        // THX application profiles observe the same verified statuses (managed
        // ServiceThxAudioAutomationLoop); a reconnect, a stale status or a lost
        // Origin marks them unavailable and cancels the running application.
        #[cfg(feature = "agent-thx-audio-v1")]
        let thx_audio = super::thx_audio::Automation::new();
        // The lighting suppression role reads the profile's lighting power
        // policy from the same verified statuses and sends only edges; a
        // reconnect or an unreadable status discards what it has sent.
        #[cfg(feature = "agent-lighting-policy-v1")]
        let lighting = Arc::new(super::lighting::suppression::Feed::default());
        // The lighting input roles read the same statuses: the playback mute
        // state is sent again after every reconnect, and frames render only
        // while the status names their ownership.
        #[cfg(feature = "agent-lighting-input-v1")]
        let lighting_input = Arc::new(super::lighting::input::Feed::default());
        // The key-triggered role reads the same statuses: it observes keys only
        // while the status names Reactive or Ripple ownership.
        #[cfg(feature = "agent-lighting-reactive-v1")]
        let lighting_reactive = Arc::new(super::lighting::reactive::Feed::default());
        // The microphone mute role reads the same statuses: its state is sent
        // again after every reconnect, and only while the status lists the
        // indicator.
        #[cfg(feature = "agent-microphone-mute-v1")]
        let microphone_mute = Arc::new(super::lighting::microphone::Feed::default());
        // The Dynamic Lighting observation reads the same statuses: which listed
        // model to observe, and the advisory the Service already publishes.
        #[cfg(feature = "agent-dynamic-lighting-v1")]
        let dynamic_lighting = Arc::new(super::lighting::dynamic_lighting::Feed::default());
        // The special-keys role reads the same statuses: it admits a key only
        // while the status lets the Agent bind it, and forgets its queued
        // presses on a reconnect.
        #[cfg(feature = "agent-special-keys-v1")]
        let special_keys = Arc::new(super::special_keys::Feed::default());
        #[cfg(feature = "agent-special-keys-v1")]
        let special_key_bindings = Arc::new(super::special_keys::Bound::default());
        // The performance shortcuts read the same statuses: the latest selects the
        // next preset, and they release Fn where managed resets its Fn input
        // (`fn_input_reset`), where a pending Fn+P is canceled and a pending
        // button press survives, as in managed. Their feature builds the special
        // keys, whose overridden M4 press is theirs, as in managed's one source.
        #[cfg(feature = "agent-performance-shortcut-v1")]
        let (performance_shortcuts, performance_previews) =
            super::performance_shortcut::create(function_key.clone());
        #[cfg(feature = "agent-performance-shortcut-v1")]
        let performance_m4: super::performance_shortcut::M4Override = Arc::new(
            super::special_keys::overrides_m4(special_keys.clone(), special_key_bindings.clone()),
        );
        // The default Fn layer in the function-row hook queues Fn+P here, as
        // managed's layer publishes `FunctionP` to the same queue.
        #[cfg(feature = "agent-function-row-v1")]
        let function_row_performance: Option<super::function_row::PerformancePort> = {
            #[cfg(feature = "agent-performance-shortcut-v1")]
            {
                Some(super::performance_shortcut::function_p(
                    performance_shortcuts.clone(),
                ))
            }
            #[cfg(not(feature = "agent-performance-shortcut-v1"))]
            None
        };
        let canceled = async {
            let result = async {
                loop {
                    match unsafe { WaitForSingleObject(stop.as_raw_handle(), 0) } {
                        WAIT_OBJECT_0 => {
                            // A deliberate stop must not be restarted.
                            restart.deliberate_stop(&deliberate);
                            return Ok::<(), io::Error>(());
                        }
                        WAIT_TIMEOUT => (),
                        _ => return Err(io::Error::last_os_error()),
                    }
                    super::verify_origin(&origin)?;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            .await;
            #[cfg(openblade_display_write)]
            power.retire();
            result
        };
        tokio::pin!(canceled);
        let watch = service_client::watch_status(
            Some(&authority),
            std::future::pending::<()>(),
            |update| {
                // Special keys first: it is the role that can still start a Service
                // request for a press the previous status admitted, so an unverified
                // status must withdraw its admission before an earlier role's error
                // ends the chain. Its error is returned at once, so with it built no
                // later role, the performance shortcuts included, sees an unverified
                // status: the watcher ends instead, and every role ends with it.
                #[cfg(feature = "agent-special-keys-v1")]
                super::special_keys::publish_status(&special_keys, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-performance-shortcut-v1")]
                super::performance_shortcut::publish_status(
                    &performance_shortcuts,
                    &update,
                    || super::verify_origin(&origin),
                )?;
                #[cfg(feature = "agent-application-reporter-v1")]
                super::application::publish_status(&profiles, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-function-row-v1")]
                super::function_row::publish_status(&function_row, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-power-mode-automation-v1")]
                super::power_mode::publish_status(&power_mode, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-thx-audio-v1")]
                super::thx_audio::publish_status(&thx_audio, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-lighting-policy-v1")]
                super::lighting::suppression::publish_status(&lighting, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-lighting-input-v1")]
                super::lighting::input::publish_status(&lighting_input, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-lighting-reactive-v1")]
                super::lighting::reactive::publish_status(&lighting_reactive, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-microphone-mute-v1")]
                super::lighting::microphone::publish_status(&microphone_mute, &update, || {
                    super::verify_origin(&origin)
                })?;
                #[cfg(feature = "agent-dynamic-lighting-v1")]
                super::lighting::dynamic_lighting::publish_status(
                    &dynamic_lighting,
                    &update,
                    || super::verify_origin(&origin),
                )?;
                #[cfg(openblade_display_write)]
                let result = (|| {
                    super::verify_origin(&origin)?;
                    match update {
                        service_client::StatusUpdate::Opened(value) => {
                            value.require_fresh()?;
                            let snapshot = value.into_observation().snapshot;
                            let admit = || {
                                power.opened(
                                    snapshot.display_power_source(),
                                    snapshot.display_manual_external_power(),
                                )
                            };
                            #[cfg(feature = "agent-display-automation-v1")]
                            automation.observe(&snapshot, admit)?;
                            #[cfg(not(feature = "agent-display-automation-v1"))]
                            admit();
                        }
                        service_client::StatusUpdate::Event(value) => {
                            value.require_fresh()?;
                            let snapshot = &value.snapshot;
                            let admit = || {
                                power.observed(
                                    snapshot.display_power_source(),
                                    snapshot.display_manual_external_power(),
                                )
                            };
                            #[cfg(feature = "agent-display-automation-v1")]
                            automation.observe(snapshot, admit)?;
                            #[cfg(not(feature = "agent-display-automation-v1"))]
                            admit();
                        }
                        service_client::StatusUpdate::Reconnecting => {
                            power.unavailable();
                            #[cfg(feature = "agent-display-automation-v1")]
                            automation.unavailable()?;
                        }
                    }
                    Ok(())
                })();
                #[cfg(openblade_display_write)]
                if result.is_err() {
                    power.unavailable();
                    #[cfg(feature = "agent-display-automation-v1")]
                    let _ = automation.unavailable();
                }
                #[cfg(openblade_display_write)]
                return result;
                // No firmware projection is claimed by a metadata subscription.
                #[cfg(not(openblade_display_write))]
                {
                    super::verify_origin(&origin)?;
                    match update {
                        service_client::StatusUpdate::Opened(value) => value.require_fresh(),
                        service_client::StatusUpdate::Event(value) => value.require_fresh(),
                        service_client::StatusUpdate::Reconnecting => Ok(()),
                    }
                }
            },
        );
        #[cfg(openblade_display_write)]
        let watch = async {
            let result = watch.await;
            power.retire();
            result
        };
        #[cfg(all(feature = "agent-display-query-v1", not(openblade_display_write)))]
        let display = |feature_stop| super::display_query::run(origin.clone(), feature_stop);
        #[cfg(all(openblade_display_write, not(feature = "agent-display-automation-v1")))]
        let display = |feature_stop| {
            super::display_query::run(
                origin.clone(),
                feature_stop,
                power.clone(),
                #[cfg(openblade_function_row_display)]
                display_port.clone(),
            )
        };
        #[cfg(feature = "agent-display-automation-v1")]
        let display = |feature_stop| {
            super::display_query::run(
                origin.clone(),
                feature_stop,
                power.clone(),
                automation.clone(),
                #[cfg(openblade_function_row_display)]
                display_port.clone(),
            )
        };
        #[cfg(not(openblade_agent_endpoint))]
        {
            tokio::select! { result = &mut canceled => result, result = watch => result }
        }
        #[cfg(openblade_agent_endpoint)]
        {
            use super::feature_lifetime::{feature, run_all};
            // Every selected endpoint shares one stop signal and is drained
            // before the stop event, Origin and status custody are released.
            let mut features = Vec::new();
            #[cfg(feature = "agent-battery-report-v1")]
            features.push(feature(|feature_stop| {
                super::battery::run(origin.clone(), feature_stop)
            }));
            #[cfg(feature = "agent-application-reporter-v1")]
            features.push(feature(|feature_stop| {
                super::application::run(origin.clone(), feature_stop, profiles.subscribe())
            }));
            #[cfg(feature = "agent-display-query-v1")]
            features.push(feature(display));
            #[cfg(feature = "agent-gpu-v1")]
            features.push(feature(|feature_stop| {
                super::gpu::run(origin.clone(), feature_stop)
            }));
            #[cfg(feature = "agent-thx-audio-v1")]
            features.push(feature(|feature_stop| {
                super::thx_audio::run(origin.clone(), feature_stop, thx_audio.clone())
            }));
            #[cfg(feature = "agent-function-row-v1")]
            features.push(feature(|feature_stop| {
                super::function_row::run(
                    origin.clone(),
                    feature_stop,
                    function_row.clone(),
                    function_row_performance.clone(),
                    driver_owner.clone(),
                    #[cfg(openblade_function_row_display)]
                    display_port.clone(),
                )
            }));
            #[cfg(feature = "agent-power-mode-automation-v1")]
            features.push(feature(|feature_stop| {
                super::power_mode::run(origin.clone(), feature_stop, power_mode.clone())
            }));
            #[cfg(feature = "agent-session-power-relay-v1")]
            features.push(feature(|feature_stop| {
                // Managed's power notification resets the same Fn input, and
                // with it cancels a pending Fn+P.
                #[cfg(feature = "agent-function-row-v1")]
                let reset_input: Option<super::power_relay::InputReset> = {
                    let function_row = function_row.clone();
                    #[cfg(feature = "agent-performance-shortcut-v1")]
                    let shortcuts = performance_shortcuts.clone();
                    Some(Box::new(move || {
                        function_row.reset_input();
                        #[cfg(feature = "agent-performance-shortcut-v1")]
                        shortcuts.cancel_function_p();
                    }))
                };
                #[cfg(not(feature = "agent-function-row-v1"))]
                let reset_input = None;
                super::power_relay::run(origin.clone(), feature_stop, reset_input)
            }));
            #[cfg(feature = "agent-lighting-policy-v1")]
            features.push(feature(|feature_stop| {
                super::lighting::suppression::run(origin.clone(), feature_stop, lighting.clone())
            }));
            #[cfg(feature = "agent-lighting-input-v1")]
            features.push(feature(|feature_stop| {
                super::lighting::input::run_mute(
                    origin.clone(),
                    feature_stop,
                    lighting_input.clone(),
                )
            }));
            #[cfg(feature = "agent-lighting-input-v1")]
            features.push(feature(|feature_stop| {
                super::lighting::input::run_frames(
                    origin.clone(),
                    feature_stop,
                    lighting_input.clone(),
                )
            }));
            #[cfg(feature = "agent-lighting-reactive-v1")]
            features.push(feature(|feature_stop| {
                super::lighting::reactive::run(
                    origin.clone(),
                    feature_stop,
                    lighting_reactive.clone(),
                )
            }));
            #[cfg(feature = "agent-microphone-mute-v1")]
            features.push(feature(|feature_stop| {
                super::lighting::microphone::run(
                    origin.clone(),
                    feature_stop,
                    microphone_mute.clone(),
                )
            }));
            #[cfg(feature = "agent-dynamic-lighting-v1")]
            features.push(feature(|feature_stop| {
                super::lighting::dynamic_lighting::run(
                    origin.clone(),
                    feature_stop,
                    dynamic_lighting.clone(),
                )
            }));
            #[cfg(feature = "agent-snap-tap-windows-v1")]
            features.push(feature(|feature_stop| {
                super::snap_tap::run(
                    origin.clone(),
                    feature_stop,
                    driver_owner.clone(),
                    #[cfg(all(
                        feature = "agent-snap-tap-driver-v1",
                        feature = "agent-function-row-v1"
                    ))]
                    function_row.clone(),
                    #[cfg(all(
                        feature = "agent-snap-tap-driver-v1",
                        openblade_function_row_brightness
                    ))]
                    display_port.clone(),
                )
            }));
            #[cfg(feature = "agent-special-keys-v1")]
            features.push(feature(|feature_stop| {
                super::special_keys::run(
                    origin.clone(),
                    feature_stop,
                    special_keys.clone(),
                    special_key_bindings.clone(),
                    function_key.clone(),
                )
            }));
            #[cfg(feature = "agent-performance-shortcut-v1")]
            features.push(feature(|feature_stop| {
                super::performance_shortcut::run(
                    origin.clone(),
                    feature_stop,
                    performance_shortcuts.clone(),
                    performance_previews,
                    performance_m4.clone(),
                )
            }));
            #[cfg(openblade_agent_function_key)]
            features.push(feature(|feature_stop| {
                super::function_key::run(feature_stop, function_key.clone())
            }));
            run_all(canceled, watch, features).await
        }
    });
    classify_run(result, deliberate.get())
}

/// Retires display power admission on every exit from the monitor runtime.
#[cfg(openblade_display_write)]
struct Retire(super::power_admission::PowerAdmission);
#[cfg(openblade_display_write)]
impl Drop for Retire {
    fn drop(&mut self) {
        self.0.retire();
    }
}
