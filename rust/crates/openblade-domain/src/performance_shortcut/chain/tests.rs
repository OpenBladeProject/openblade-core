use super::*;

const SILENT: i32 = 0;
const BALANCED: i32 = 1;
const PERFORMANCE: i32 = 2;
const BATTERY_SAVER: i32 = 3;
const BATTERY_BALANCED: i32 = 4;
const PRESETS: [i32; 6] = [
    SILENT,
    BALANCED,
    PERFORMANCE,
    BATTERY_SAVER,
    BATTERY_BALANCED,
    CUSTOM,
];
const LEVELS: [(u8, u8); 2] = [(1, 2), (0, 0)];

fn view() -> View<'static> {
    View {
        device_verified: true,
        writes_blocked: false,
        active_power_source: PLUGGED_IN,
        observation_reason: 0,
        external_power_present: true,
        control_access: ACTIVE,
        hyper_boost_restore_pending: false,
        external_performance: false,
        unconfirmed_performance: false,
        unconfirmed_fans: false,
        desired_performance: BALANCED,
        confirmed: Some(Confirmed {
            performance: Some(BALANCED),
            fans: Some(AUTOMATIC),
            hyper_boost_active: Some(false),
            custom: None,
        }),
        capabilities: Some(Capabilities {
            performance_presets: &PRESETS,
            custom: Some(CustomCapabilities {
                combinations: &LEVELS,
                maximum_fans: false,
            }),
            ordinary_on_unclassified_external_power: true,
        }),
        override_custom: None,
    }
}

#[test]
fn presses_chain_from_the_optimistic_preset_until_the_chain_completes() {
    let mut chain = Chain::default();
    let status = view();
    let first = chain.begin(Source::FunctionP, Some(&status));
    assert_eq!(first.target, Some(SILENT));
    assert_eq!(first.power_source, Some(PLUGGED_IN));
    let second = chain.begin(Source::FunctionP, Some(&status));
    assert_eq!((second.target, second.generation), (Some(PERFORMANCE), 2));
    // A new status mid-chain keeps the optimistic preset.
    chain.status_replaced();
    assert_eq!(chain.optimistic(), Some(PERFORMANCE));
    // Only the latest press completes the chain.
    assert!(!chain.complete(first.generation, false));
    assert!(chain.complete(second.generation, false));
    assert_eq!(chain.optimistic(), None);
    assert_eq!(
        chain.begin(Source::FunctionP, Some(&status)).target,
        Some(SILENT)
    );
    assert!(chain.complete(3, true));
    chain.status_replaced();
    assert_eq!(chain.optimistic(), None);
}

#[test]
fn an_unverified_blocked_or_missing_status_selects_nothing() {
    let mut chain = Chain::default();
    let blocked = View {
        writes_blocked: true,
        ..view()
    };
    for status in [None, Some(&blocked)] {
        let intent = chain.begin(Source::DedicatedButton, status);
        assert_eq!((intent.target, intent.power_source), (None, None));
    }
}

#[test]
fn confirmed_drift_and_battery_select_their_own_cycles() {
    let mut chain = Chain::default();
    let drifted = View {
        external_performance: true,
        confirmed: Some(Confirmed {
            performance: Some(PERFORMANCE),
            ..view().confirmed.unwrap()
        }),
        ..view()
    };
    assert_eq!(
        chain.begin(Source::FunctionP, Some(&drifted)).target,
        Some(CUSTOM)
    );
    chain.complete(1, false);
    let battery = View {
        active_power_source: BATTERY,
        desired_performance: BATTERY_BALANCED,
        ..view()
    };
    assert_eq!(
        chain.begin(Source::FunctionP, Some(&battery)).target,
        Some(BATTERY_SAVER)
    );
}

#[test]
fn unclassified_power_cycles_ordinary_presets_only_when_admitted() {
    let mut chain = Chain::default();
    let unclassified = View {
        active_power_source: EXTERNAL_UNKNOWN,
        desired_performance: PERFORMANCE,
        ..view()
    };
    let intent = chain.begin(Source::FunctionP, Some(&unclassified));
    assert_eq!(intent.target, Some(CUSTOM));
    assert_eq!(intent.power_source, Some(EXTERNAL_UNKNOWN));
    assert_eq!(
        settings(Some(&unclassified), &intent, CUSTOM),
        Ok(Settings::Ordinary(Custom::DEFAULT))
    );
    chain.complete(1, false);
    // The default levels are not admitted: Custom leaves the cycle.
    let custom_refused = View {
        capabilities: Some(Capabilities {
            custom: Some(CustomCapabilities {
                combinations: &[(0, 0)],
                maximum_fans: false,
            }),
            ..unclassified.capabilities.unwrap()
        }),
        ..unclassified
    };
    assert_eq!(
        chain.begin(Source::FunctionP, Some(&custom_refused)).target,
        Some(BALANCED)
    );
    assert_eq!(
        settings(Some(&custom_refused), &intent, CUSTOM),
        Err(CUSTOM_NOT_ADMITTED)
    );
    chain.complete(2, false);
    let hyper_boost = View {
        confirmed: Some(Confirmed {
            hyper_boost_active: Some(true),
            ..view().confirmed.unwrap()
        }),
        ..unclassified
    };
    assert_eq!(
        chain.begin(Source::FunctionP, Some(&hyper_boost)).target,
        None
    );
    assert_eq!(
        settings(Some(&hyper_boost), &intent, CUSTOM),
        Err(ORDINARY_UNAVAILABLE)
    );
}

#[test]
fn an_override_is_refused_when_the_state_or_power_source_changed() {
    let intent = Intent {
        source: Source::FunctionP,
        power_source: Some(PLUGGED_IN),
        target: Some(CUSTOM),
        generation: 1,
    };
    assert_eq!(settings(None, &intent, CUSTOM), Err(STATE_UNAVAILABLE));
    let battery = View {
        active_power_source: BATTERY,
        ..view()
    };
    assert_eq!(
        settings(Some(&battery), &intent, CUSTOM),
        Err(POWER_SOURCE_CHANGED)
    );
    assert_eq!(
        settings(Some(&view()), &intent, CUSTOM),
        Ok(Settings::Profile)
    );
    assert_eq!(settings(Some(&view()), &intent, SILENT), Ok(Settings::None));
}

#[test]
fn readback_confirms_only_the_target_under_its_power_source() {
    let intent = Intent {
        source: Source::FunctionP,
        power_source: Some(PLUGGED_IN),
        target: Some(BALANCED),
        generation: 1,
    };
    assert!(readback_matches(&intent, Some(&view())));
    assert!(!readback_matches(&intent, None));
    let battery = View {
        active_power_source: BATTERY,
        ..view()
    };
    assert!(!readback_matches(&intent, Some(&battery)));
    let cycle = Intent {
        target: None,
        ..intent
    };
    assert!(!readback_matches(&cycle, Some(&view())));
}

#[test]
fn outcomes_notify_as_managed() {
    let selected = Intent {
        source: Source::FunctionP,
        power_source: Some(PLUGGED_IN),
        target: Some(SILENT),
        generation: 1,
    };
    let cycle = Intent {
        target: None,
        ..selected
    };
    let quiet = Outcome {
        notice: None,
        failed: false,
    };
    assert_eq!(
        outcome(&selected, Reply::Result(APPLIED, "m"), false, true),
        quiet
    );
    assert_eq!(
        outcome(&cycle, Reply::Result(APPLIED, "m"), false, true).notice,
        Some(Notice::Applied("m"))
    );
    for status in [STORED, BLOCKED] {
        let reply = Reply::Result(status, "m");
        assert_eq!(
            outcome(&selected, reply, false, true).notice,
            Some(Notice::Failed("m"))
        );
        assert_eq!(outcome(&selected, reply, false, false), quiet);
        assert_eq!(outcome(&cycle, reply, false, true), quiet);
    }
    let failed = outcome(&cycle, Reply::Result(FAILED, "m"), false, true);
    assert_eq!(
        (failed.notice, failed.failed),
        (Some(Notice::Failed("m")), true)
    );
    let lost = outcome(&selected, Reply::Failed("x"), false, false);
    assert_eq!((lost.notice, lost.failed), (None, true));
    // A readback that confirms the target hides the failure from the user.
    let covered = outcome(&selected, Reply::Failed("x"), true, true);
    assert_eq!((covered.notice, covered.failed), (None, true));
    assert_eq!(
        outcome(&selected, Reply::Result(BLOCKED, "m"), true, true),
        quiet
    );
    assert!(Reply::Result(STORED, "").needs_refresh());
    assert!(!Reply::Result(APPLIED, "").needs_refresh());
    assert!(Reply::Result(STORED, "").applied(true));
}

#[test]
fn the_selected_preset_is_read_from_the_last_marker() {
    assert_eq!(selected_preset("Fn+P selected Silent."), Some(SILENT));
    assert_eq!(
        selected_preset("The performance button selected Maximum Power."),
        Some(7)
    );
    assert_eq!(
        selected_preset("x selected Turbo. y selected BatterySaver.."),
        Some(3)
    );
    assert_eq!(selected_preset("Fn+P selected 5."), Some(CUSTOM));
    assert_eq!(selected_preset("Fn+P selected silent."), None);
    assert_eq!(selected_preset("Fn+P selected 10."), None);
    assert_eq!(selected_preset("Fn+P chose Silent."), None);
    assert_eq!(selected_preset("  "), None);
}
