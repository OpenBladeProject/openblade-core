//! The managed-recorded base-audio vectors (`thx-base-audio-vectors.json`,
//! `ThxBaseAudioNativeVectorTests`): the recipe identity, the inventory
//! digest, every evaluation with its trust calls, the capture composition,
//! the sanitizer and the model gate, plus the edges managed cannot record.
use super::super::admission::PROFILES;
use super::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};

const VECTORS: &str = include_str!("../../../../tests/data/thx-base-audio-vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn profile(model: &str) -> &'static Profile {
    PROFILES
        .iter()
        .find(|profile| profile.model_number == model)
        .unwrap()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn texts(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(text).collect()
}

fn node(value: &Value) -> Node {
    Node {
        id: text(&value["id"]),
        parent: text(&value["parent"]),
        hardware_ids: texts(&value["hardwareIds"]),
        compatible_ids: texts(&value["compatibleIds"]),
        status: value["status"].as_u64().unwrap() as u32,
        problem: value["problem"].as_u64().unwrap() as u32,
        published_inf: text(&value["publishedInf"]),
        store_inf: text(&value["storeInf"]),
        section: text(&value["section"]),
        provider: text(&value["provider"]),
        version: text(&value["version"]),
        service: text(&value["service"]),
        class: text(&value["class"]),
    }
}

/// The recorder's `Padding` device `index`: it only counts toward the bound.
fn padding(index: u64) -> Node {
    Node {
        id: format!(r"ROOT\PAD\{index}"),
        ..Node::default()
    }
}

fn nodes(value: &Value) -> Vec<Node> {
    value.as_array().unwrap().iter().map(node).collect()
}

/// The recorder's `Create(type, message, code)`.
fn fault(value: &Value) -> Failure {
    let type_name: &'static str = Box::leak(text(&value["type"]).into_boxed_str());
    if type_name == "Win32Exception" {
        return Failure::win32(value["code"].as_u64().unwrap() as u32);
    }
    Failure::new(type_name, text(&value["message"]))
}

fn snapshot(value: &Value) -> Snapshot {
    Snapshot {
        exact_root: value["exactRoot"].as_bool().unwrap(),
        ready: value["ready"].as_bool().unwrap(),
        can_install: value["canInstall"].as_bool().unwrap(),
        target: text(&value["target"]),
        identity: text(&value["identity"]),
    }
}

/// The recorder's scripted verifier: the rule for `key`, else `fallback`.
fn apply(rules: &Value, key: &str, fallback: String) -> Result<String, Failure> {
    match rules
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| eq_ci(rule["inf"].as_str().unwrap(), key))
    {
        Some(rule) if !rule["throw"].is_null() => Err(fault(&rule["throw"])),
        Some(rule) if !rule["result"].is_null() => Ok(text(&rule["result"])),
        _ => Ok(fallback),
    }
}

#[test]
fn the_managed_exception_hresults_match() {
    let vectors = vectors();
    for exception in vectors["exceptions"].as_array().unwrap() {
        let name = exception["type"].as_str().unwrap();
        let expected =
            u32::from_str_radix(&exception["hresult"].as_str().unwrap()[2..], 16).unwrap();
        let failure = fault(&json!({"type": name, "message": "m", "code": 5}));
        assert_eq!(failure.hresult, expected, "{name}");
        assert!(failure.caught(), "{name}");
    }
}

#[test]
fn the_compiled_recipes_match_the_managed_recipe_identity() {
    let vectors = vectors();
    let recipes = vectors["recipes"].as_array().unwrap();
    assert_eq!(recipes.len(), 3);
    for recorded in recipes {
        let recipe = for_model(recorded["model"].as_str().unwrap()).unwrap();
        assert_eq!(recipe.family, recorded["family"].as_str().unwrap());
        assert_eq!(
            upper_hex(&Sha256::digest(recipe.identity_json().as_bytes())),
            recorded["identitySha256"].as_str().unwrap()
        );
    }
}

#[test]
fn an_unreviewed_recipe_does_not_load() {
    // A Windows checkout may carry either line ending.
    let source =
        include_str!("../../../../../../src/OpenBlade.SessionAgent/ThxBaseAudioPackage.json")
            .replace("\r\n", "\n");
    assert!(recipe::parse_for_test(&source).is_ok());
    for (from, to) in [
        ("https://catalog.s.download", "http://catalog.s.download"),
        (
            "https://catalog.s.download",
            "https://user@catalog.s.download",
        ),
        (
            "\"rootInf\": \"IntcAudioBus.inf\"",
            "\"rootInf\": \"..\\\\IntcAudioBus.inf\"",
        ),
        ("\"path\": \"IntcAudioBus.sys\"", "\"path\": \"CON.sys\""),
        (
            "\"IntcAudioBus.inf\",\n          \"IntcAudioBus.sys\"\n        ]\n      },\n      {\n        \"infName\"",
            "\"IntcAudioBus.inf\",\n          \"Missing.sys\"\n        ]\n      },\n      {\n        \"infName\"",
        ),
    ] {
        assert!(source.contains(from), "{from}");
        let changed = source.replacen(from, to, 1);
        assert!(recipe::parse_for_test(&changed).is_err(), "{to}");
    }
    assert_eq!(
        for_model("RZ09-0482").unwrap_err().type_name,
        "ArgumentOutOfRangeException"
    );
}

#[test]
fn the_inventory_digest_matches_system_text_json() {
    let vectors = vectors();
    for digest in vectors["digests"].as_array().unwrap() {
        let nodes = nodes(&digest["nodes"]);
        let references: Vec<&Node> = nodes.iter().collect();
        let serialized = json::nodes(&references);
        assert_eq!(serialized, digest["json"].as_str().unwrap());
        assert_eq!(
            upper_hex(&Sha256::digest(serialized.as_bytes())),
            digest["sha256"].as_str().unwrap()
        );
    }
}

#[test]
fn the_managed_base_audio_evaluations_replay() {
    let vectors = vectors();
    let evaluations = vectors["evaluations"].as_array().unwrap();
    assert!(evaluations.len() >= 60);
    for case in evaluations {
        let name = case["name"].as_str().unwrap();
        let mut inventory = nodes(&case["nodes"]);
        inventory.extend((0..case["padding"].as_u64().unwrap()).map(padding));
        let calls = RefCell::new(Vec::new());
        let result = evaluate(
            profile(case["model"].as_str().unwrap()),
            &inventory,
            |node, recipe| {
                assert!(std::ptr::eq(
                    recipe,
                    for_model(case["model"].as_str().unwrap()).unwrap()
                ));
                calls
                    .borrow_mut()
                    .push(json!({"verifier": "pinned", "nodeId": node.id}));
                let file = file_name(&node.store_inf);
                apply(&case["pinned"], file, format!("{file}=trusted-hash"))
            },
            |inf, sys, bound| {
                calls.borrow_mut().push(json!({
                    "verifier": "inbox", "inf": inf, "sys": sys, "boundStoreInf": bound
                }));
                apply(&case["inbox"], inf, format!("{inf}=trusted-windows-member"))
            },
        )
        .unwrap_or_else(|failure| panic!("{name}: {failure:?}"));
        assert_eq!(result, snapshot(&case["expected"]), "{name}");
        assert_eq!(Value::Array(calls.into_inner()), case["calls"], "{name}");
    }
}

/// A scripted capture host.
struct Scripted {
    host: Result<Option<&'static Profile>, Failure>,
    inventory: Result<Vec<Node>, Failure>,
    host_reads: Cell<usize>,
    inventory_reads: Cell<usize>,
}

impl Scripted {
    fn new(
        host: Result<Option<&'static Profile>, Failure>,
        inventory: Result<Vec<Node>, Failure>,
    ) -> Self {
        Self {
            host,
            inventory,
            host_reads: Cell::new(0),
            inventory_reads: Cell::new(0),
        }
    }
}

impl Host for Scripted {
    fn exact_host_profile(&self) -> Result<Option<&'static Profile>, Failure> {
        self.host_reads.set(self.host_reads.get() + 1);
        self.host.clone()
    }

    fn inventory(&self, _: &Profile) -> Result<Vec<Node>, Failure> {
        self.inventory_reads.set(self.inventory_reads.get() + 1);
        self.inventory.clone()
    }

    fn verify_pinned(&self, node: &Node, _: &Recipe) -> Result<String, Failure> {
        Ok(format!("{}=trusted-hash", file_name(&node.store_inf)))
    }

    fn verify_inbox(&self, inf: &str, _: &str, _: &str) -> Result<String, Failure> {
        Ok(format!("{inf}=trusted-windows-member"))
    }
}

#[test]
fn the_managed_base_audio_captures_replay() {
    let vectors = vectors();
    for case in vectors["captures"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let host = if case["hostThrow"].is_null() {
            Ok(case["host"].as_str().map(profile))
        } else {
            Err(fault(&case["hostThrow"]))
        };
        let inventory = if case["inventoryThrow"].is_null() {
            Ok(if case["nodes"].is_null() {
                Vec::new()
            } else {
                nodes(&case["nodes"])
            })
        } else {
            Err(fault(&case["inventoryThrow"]))
        };
        let scripted = Scripted::new(host, inventory);
        let result = capture(profile(case["model"].as_str().unwrap()), &scripted);
        match case["escapes"].as_str() {
            // Managed's filters do not catch it, so it reaches the dispatcher.
            Some(escapes) => assert_eq!(result.unwrap_err().type_name, escapes, "{name}"),
            None => assert_eq!(
                result.unwrap_or_else(|failure| panic!("{name}: {failure:?}")),
                snapshot(&case["expected"]),
                "{name}"
            ),
        }
        assert_eq!(
            scripted.inventory_reads.get() as u64,
            case["inventoryCalls"].as_u64().unwrap(),
            "{name}"
        );
    }
}

#[test]
fn the_managed_base_audio_sanitizer_replays() {
    let vectors = vectors();
    for case in vectors["sanitizer"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let provided = if case["providerThrow"].is_null() {
            Ok((!case["snapshot"].is_null()).then(|| snapshot(&case["snapshot"])))
        } else {
            Err(fault(&case["providerThrow"]))
        };
        let proof = diagnostic_proof(provided, &texts(&case["tokens"]));
        let expected = &case["expected"];
        let expected = (!expected.is_null()).then(|| Proof {
            exact_root: expected["exactRoot"].as_bool().unwrap(),
            ready: expected["ready"].as_bool().unwrap(),
            can_install: expected["canInstall"].as_bool().unwrap(),
            detail: text(&expected["detail"]),
        });
        assert_eq!(proof, expected, "{name}");
        if let Some(proof) = &proof {
            assert!(super::super::wire::valid_base_audio(proof), "{name}");
        }
    }
}

#[test]
fn only_models_with_a_reviewed_recipe_are_captured() {
    let vectors = vectors();
    for case in vectors["gating"].as_array().unwrap() {
        let host = Ok(case["model"].as_str().map(profile));
        let scripted = Scripted::new(host, Ok(Vec::new()));
        let captured = capture_for_diagnostics(&scripted).unwrap();
        let queried = case["queried"].as_bool().unwrap();
        assert_eq!(captured.is_some(), queried, "{case}");
        assert_eq!(
            scripted.host_reads.get(),
            if queried { 2 } else { 1 },
            "{case}"
        );
    }
}

#[test]
fn an_uncaught_failure_escapes_to_the_diagnostic_failure() {
    let realtek = profile("RZ09-0528");
    let usb = Node {
        id: r"USB\VID_1532&PID_02C6\fixture".into(),
        ..Node::default()
    };
    let root = Node {
        id: r"HDAUDIO\ROOT".into(),
        parent: r"PCI\HDA".into(),
        hardware_ids: vec![realtek.codec_hardware_ids[0].into()],
        status: 0x0180_200A,
        published_inf: "oem42.inf".into(),
        store_inf: r"C:\Windows\System32\DriverStore\FileRepository\x\HDXACPRazer.inf".into(),
        section: "IntcAzAudModel.NTamd64".into(),
        provider: "Realtek Semiconductor Corp.".into(),
        version: "6.0.9906.1".into(),
        service: "IntcAzAudAddService".into(),
        class: "MEDIA".into(),
        ..Node::default()
    };
    let escaped = evaluate(
        realtek,
        &[usb.clone(), root.clone()],
        |_, _| Err(Failure::new("OperationCanceledException", "canceled")),
        |_, _, _| unreachable!(),
    )
    .unwrap_err();
    assert_eq!(escaped.type_name, "OperationCanceledException");
    // The capture lets it through as well, and the sanitizer names it.
    let proof = diagnostic_proof(Err(escaped), &[]).unwrap();
    assert_eq!(
        proof.detail,
        "The base-audio diagnostic query failed: OperationCanceledException."
    );
    assert!(!proof.ready && !proof.can_install && !proof.exact_root);
}

#[test]
fn windows_file_errors_map_to_the_managed_exceptions() {
    for (code, type_name, hresult) in [
        (2, "FileNotFoundException", 0x8007_0002),
        (3, "DirectoryNotFoundException", 0x8007_0003),
        (5, "UnauthorizedAccessException", 0x8007_0005),
        (206, "PathTooLongException", 0x8007_00CE),
        (32, "IOException", 0x8007_0020),
        (995, "OperationCanceledException", 0x8013_153B),
    ] {
        let failure = Failure::file_error(code);
        assert_eq!((failure.type_name, failure.hresult), (type_name, hresult));
    }
    assert!(!Failure::file_error(995).caught());
}

#[test]
fn a_cut_surrogate_pair_is_dropped_whole() {
    let detail = format!("{}\u{1F600}tail", "x".repeat(MAXIMUM_DETAIL - 1));
    let proof = diagnostic_proof(
        Ok(Some(Snapshot {
            exact_root: true,
            ready: false,
            can_install: false,
            target: String::new(),
            identity: detail,
        })),
        &[],
    )
    .unwrap();
    assert_eq!(proof.detail, "x".repeat(MAXIMUM_DETAIL - 1));
}

#[test]
fn the_proof_is_omitted_or_serialized_as_managed_writes_it() {
    let mut response = super::super::wire::Response::new(
        "0f8fad5b-d9cb-469f-a165-70867728950e",
        super::super::wire::Status::Succeeded,
        super::super::wire::Availability::Available,
        None,
        None,
    );
    assert!(
        !serde_json::to_string(&response)
            .unwrap()
            .contains("baseAudio")
    );
    response.base_audio = Some(Proof {
        exact_root: true,
        ready: false,
        can_install: true,
        detail: "Install.".into(),
    });
    let body: Value = serde_json::from_slice(&response.frame().unwrap()[4..]).unwrap();
    assert_eq!(
        body["baseAudio"],
        json!({"exactRoot": true, "ready": false, "canInstall": true, "detail": "Install."})
    );
    for (exact_root, ready, can_install, detail) in [
        (false, true, false, "Ready."),
        (true, true, true, "Both."),
        (true, false, false, " padded"),
        (true, false, false, ""),
    ] {
        response.base_audio = Some(Proof {
            exact_root,
            ready,
            can_install,
            detail: detail.into(),
        });
        assert!(response.validate().is_err(), "{detail}");
    }
    response.base_audio = Some(Proof {
        exact_root: true,
        ready: false,
        can_install: false,
        detail: "x".repeat(MAXIMUM_DETAIL + 1),
    });
    assert!(response.validate().is_err());
}

/// The recorded inclusive UTF-16 ranges of `section`.
fn ranges(vectors: &Value, section: &str) -> Vec<(u16, u16)> {
    vectors[section]
        .as_array()
        .unwrap()
        .iter()
        .map(|range| {
            let unit =
                |index: usize| u16::from_str_radix(range[index].as_str().unwrap(), 16).unwrap();
            (unit(0), unit(1))
        })
        .collect()
}

fn in_ranges(ranges: &[(u16, u16)], unit: u16) -> bool {
    ranges
        .iter()
        .any(|&(first, last)| (first..=last).contains(&unit))
}

/// The detail of an exact, unready snapshot whose identity is `identity`.
fn sanitized(identity: String) -> String {
    let snapshot = Snapshot {
        exact_root: true,
        ready: false,
        can_install: false,
        target: String::new(),
        identity,
    };
    diagnostic_proof(Ok(Some(snapshot)), &[]).unwrap().detail
}

#[test]
fn the_word_class_is_the_recorded_dotnet_table() {
    let vectors = vectors();
    let recorded = ranges(&vectors, "wordCharacters");
    assert_eq!(word_class::WORD_UNITS.to_vec(), recorded);
    // Through the sanitizer, for every unit Rust can hold: a word unit
    // before the name keeps the identifier, any other unit lets it match.
    for unit in (0..=u16::MAX).filter(|unit| !(0xD800..=0xDFFF).contains(unit)) {
        let character = char::from_u32(u32::from(unit)).unwrap();
        assert_eq!(
            sanitized(format!(r"{character}PCI\X")).contains(r"PCI\X"),
            in_ranges(&recorded, unit),
            "U+{unit:04X}"
        );
    }
    // .NET reads one UTF-16 unit, and a supplementary character's preceding
    // unit is a low surrogate, so an astral letter never blocks the match.
    assert!(!word_class::is_word('\u{1D400}'));
    assert_eq!(sanitized("\u{1D400}PCI\\X".into()), "\u{1D400}[REDACTED]");
}

#[test]
fn the_identifier_ends_where_dotnet_s_class_ends() {
    let vectors = vectors();
    let recorded = ranges(&vectors, "identifierEnds");
    for unit in (0..=u16::MAX).filter(|unit| !(0xD800..=0xDFFF).contains(unit)) {
        let character = char::from_u32(u32::from(unit)).unwrap();
        assert_eq!(
            sanitized(format!(r"PCI\X{character}Y")) != "[REDACTED]",
            in_ranges(&recorded, unit),
            "U+{unit:04X}"
        );
    }
}

#[test]
fn recipe_paths_follow_validate_relative_path() {
    let vectors = vectors();
    let paths = vectors["relativePaths"].as_array().unwrap();
    assert!(paths.len() >= 40);
    for case in paths {
        let path = case["path"].as_str().unwrap();
        assert_eq!(
            recipe::validate_relative_path(path).ok().as_deref(),
            case["result"].as_str(),
            "{path:?}"
        );
    }
}

#[test]
fn recipe_sources_follow_validate_source() {
    let vectors = vectors();
    for case in vectors["sources"].as_array().unwrap() {
        let source = case["source"].as_str().unwrap();
        assert_eq!(
            recipe::validate_source(source).is_ok(),
            case["accepted"].as_bool().unwrap(),
            "{source}"
        );
    }
}
