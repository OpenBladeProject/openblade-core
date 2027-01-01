//! Managed `WindowsThxDriverApiDiscoveryTests`, ported over in-memory
//! package files: binding, uniqueness, catalog failure naming, and the
//! identity as an observation rather than an allowlist.
use super::super::PROFILES;
use super::*;
use std::{cell::RefCell, collections::BTreeMap};

const STORE: &str = r"C:\Windows\System32\DriverStore\FileRepository";

/// Package files by path; each catalog verification is recorded.
#[derive(Default)]
struct Files {
    contents: BTreeMap<String, String>,
    calls: RefCell<Vec<(String, Vec<String>)>>,
    fail_service_catalog: bool,
}

impl Files {
    fn package(&mut self, directory: &str, inf: &str, members: &[&str]) -> String {
        let root = format!(r"{STORE}\{directory}");
        let inf_path = format!(r"{root}\{inf}");
        self.contents.insert(inf_path.clone(), "signed INF".into());
        self.contents.insert(
            format!(r"{root}\{}", inf.replace(".inf", ".cat")),
            "catalog".into(),
        );
        for member in members {
            self.contents
                .insert(format!(r"{root}\{member}"), "signed package member".into());
        }
        inf_path
    }
}

impl PackageFiles for Files {
    fn file_exists(&self, path: &str) -> bool {
        self.contents.contains_key(path)
    }

    fn catalogs(&self, root: &str) -> Result<Vec<String>, Fault> {
        Ok(self
            .contents
            .keys()
            .filter(|path| parent(path) == Some(root) && path.ends_with(".cat"))
            .cloned()
            .collect())
    }

    fn verify_catalog_members(&self, catalog: &str, members: &[&str]) -> Result<String, Fault> {
        if self.fail_service_catalog && file_name(catalog).contains("svc") {
            return Err(Fault::Cryptographic(
                "Windows rejected driver catalog member trust (0x800B0109).".into(),
            ));
        }
        for member in members {
            assert!(self.file_exists(member), "{member}");
        }
        self.calls.borrow_mut().push((
            catalog.to_owned(),
            members.iter().map(|member| (*member).to_owned()).collect(),
        ));
        let mut observed: Vec<String> = members
            .iter()
            .map(|member| format!("{member}:{}", self.contents[*member]))
            .collect();
        observed.sort();
        let digest = Sha256::digest(observed.join("|").as_bytes());
        Ok(digest.iter().map(|byte| format!("{byte:02X}")).collect())
    }
}

struct Fixture {
    files: Files,
    nodes: Vec<Node>,
    service: String,
}

fn node(id: &str, parent: &str, hardware_ids: &[&str], store_inf: &str) -> Node {
    Node {
        id: id.into(),
        parent: parent.into(),
        hardware_ids: hardware_ids.iter().map(|id| (*id).to_owned()).collect(),
        status: 8,
        problem: 0,
        store_inf: store_inf.into(),
    }
}

/// Managed `CreateModernFixture` for RZ09-0528.
fn modern() -> Fixture {
    let profile = &PROFILES[1];
    let mut files = Files::default();
    let codec = files.package("codec", "realtek.inf", &[]);
    let service_inf = files.package(
        "service",
        "thx_rznb11_svc.inf",
        &[profile.service_executable],
    );
    let apo = files.package("apo", "thx_rznb11_apo4.inf", profile.apo_members);
    files.contents.insert(
        format!(r"{STORE}\apo\thx_rznb11_apo4.pnf"),
        "Windows generated cache".into(),
    );
    Fixture {
        nodes: vec![
            node("codec", "", profile.codec_hardware_ids, &codec),
            node(
                "service",
                "codec",
                &[r"SWC\VEN_THX&SID_RZNB11SVC"],
                &service_inf,
            ),
            node("apo", "codec", &[r"SWC\VEN_THX&AID_RZNB11APO4"], &apo),
        ],
        service: format!(r"{STORE}\service\{}", profile.service_executable),
        files,
    }
}

#[test]
fn an_updated_catalog_member_is_accepted_with_a_new_identity() {
    let mut fixture = modern();
    let first = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert!(first.trusted, "{:?}", first.error);
    assert_eq!(first.service_binary, fixture.service);
    let calls = fixture.files.calls.take();
    assert!(
        calls
            .iter()
            .flat_map(|(_, members)| members)
            .all(|member| !member.ends_with(".pnf"))
    );
    assert!(
        calls
            .iter()
            .any(|(_, members)| members.contains(&fixture.service))
    );
    // The APO API members in the profile's declared order.
    assert_eq!(
        calls[1].1[1..],
        PROFILES[1]
            .apo_members
            .iter()
            .map(|name| format!(r"{STORE}\apo\{name}"))
            .collect::<Vec<_>>()
    );

    fixture
        .files
        .contents
        .insert(fixture.service.clone(), "new signed service version".into());
    let updated = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert!(updated.trusted, "{:?}", updated.error);
    assert_ne!(first.identity, updated.identity);
}

#[test]
fn each_api_must_be_uniquely_bound_to_the_exact_codec() {
    let fixture = modern();
    let mut unbound = fixture.nodes.clone();
    unbound[1].parent = r"UNRELATED\CODEC".into();
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &unbound,
        &fixture.service,
        None,
    );
    assert_eq!(
        evidence.error.as_deref(),
        Some(
            "The installed THX service package is missing, ambiguous, or not bound to the exact codec."
        )
    );

    let mut shared = fixture.nodes.clone();
    let mut same_package = shared[1].clone();
    same_package.id.push_str("-same-package");
    shared.push(same_package);
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &shared,
        &fixture.service,
        None,
    );
    assert!(evidence.trusted, "{:?}", evidence.error);

    let mut fixture = modern();
    let other = fixture.files.package(
        "other-service",
        "thx_rznb11_svc.inf",
        &["thx_rznb11_svc.exe"],
    );
    let mut duplicate = fixture.nodes[1].clone();
    duplicate.id.push_str("-duplicate");
    duplicate.store_inf = other;
    fixture.nodes.push(duplicate);
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert!(!evidence.trusted);
    assert!(evidence.error.unwrap().contains("ambiguous"));

    // A repeated device ID is an ambiguous inventory.
    let mut fixture = modern();
    let mut repeated = fixture.nodes[2].clone();
    repeated.id = "CODEC".into();
    fixture.nodes.push(repeated);
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert_eq!(
        evidence.error.as_deref(),
        Some("The THX device inventory is oversized or ambiguous.")
    );
}

#[test]
fn a_catalog_failure_names_the_bound_role_and_does_not_fall_back() {
    let mut fixture = modern();
    fixture.files.fail_service_catalog = true;
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert_eq!(
        evidence.error.as_deref(),
        Some(
            "The installed THX service package thx_rznb11_svc.inf failed catalog trust \
             (Windows rejected driver catalog member trust (0x800B0109).)."
        )
    );
    assert!(fixture.files.calls.borrow().is_empty());
}

#[test]
fn the_service_codec_and_members_are_checked_in_managed_order() {
    let fixture = modern();
    for (service, message) in [
        (
            "",
            "The running THX service does not use thx_rznb11_svc.exe.",
        ),
        (
            r"service\thx_rznb11_svc.exe",
            "The running THX service does not use thx_rznb11_svc.exe.",
        ),
        (
            r"C:\missing\thx_rznb11_svc.exe",
            "The running THX service does not use thx_rznb11_svc.exe.",
        ),
    ] {
        let evidence = evaluate(&fixture.files, &PROFILES[1], &fixture.nodes, service, None);
        assert_eq!(evidence.error.as_deref(), Some(message), "{service}");
    }
    let mut unhealthy = fixture.nodes.clone();
    unhealthy[0].problem = 28;
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &unhealthy,
        &fixture.service,
        None,
    );
    assert_eq!(
        evidence.error.as_deref(),
        Some("The exact THX codec binding is absent.")
    );
    // Another model's codec does not bind this profile.
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[2],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert!(!evidence.trusted);

    let mut fixture = modern();
    fixture
        .files
        .contents
        .remove(&format!(r"{STORE}\apo\thx_rznb11_apo4.dll"));
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert_eq!(
        evidence.error.as_deref(),
        Some("The installed THX APO API member thx_rznb11_apo4.dll is missing.")
    );

    // Two top-level catalogs make the package ambiguous.
    let mut fixture = modern();
    fixture
        .files
        .contents
        .insert(format!(r"{STORE}\apo\extra.cat"), "catalog".into());
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert_eq!(
        evidence.error.as_deref(),
        Some(
            "The installed THX APO package thx_rznb11_apo4.inf failed catalog trust (InvalidDataException)."
        )
    );
}

#[test]
fn ancestry_is_bounded_and_rejects_cycles() {
    let mut fixture = modern();
    // service -> hub0 -> ... -> hub15 -> codec: 16 ancestors past the
    // parent are beyond the bound.
    let mut parent = "codec".to_owned();
    for index in 0..16 {
        let id = format!("hub{index}");
        fixture.nodes.push(node(&id, &parent, &["ROOT\\HUB"], ""));
        parent = id;
    }
    fixture.nodes[1].parent = parent.clone();
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert!(!evidence.trusted);
    fixture.nodes[1].parent = "hub14".into();
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert!(evidence.trusted, "{:?}", evidence.error);

    let mut fixture = modern();
    fixture.nodes.push(node("loop", "loop", &["ROOT\\HUB"], ""));
    fixture.nodes[1].parent = "loop".into();
    let evidence = evaluate(
        &fixture.files,
        &PROFILES[1],
        &fixture.nodes,
        &fixture.service,
        None,
    );
    assert!(!evidence.trusted);
}

/// Managed `LegacyRuntimeVerifiesActualServiceAndRegisteredApoAgainstTheirBoundCatalogs`.
#[test]
fn the_legacy_service_and_registered_apo_join_their_bound_catalogs() {
    let profile = &PROFILES[4];
    assert_eq!(profile.model_number, "RZ09-0483");
    let mut files = Files::default();
    let codec = files.package("codec", "intelaudio.inf", &[]);
    let service_inf = files.package("service", "THXRTSVC.inf", &[]);
    let apo_inf = files.package("apo", "THXRTAPO.inf", &[]);
    let service = r"C:\Windows\System32\VSSrv.exe".to_owned();
    let apo = r"C:\Windows\System32\THXOutAPO-AVX2-v2.6.dll".to_owned();
    files
        .contents
        .insert(service.clone(), "installed service update".into());
    files
        .contents
        .insert(apo.clone(), "installed APO update".into());
    let nodes = vec![
        node("codec", "", profile.codec_hardware_ids, &codec),
        node(
            "service",
            "codec",
            &[r"SWC\VEN_THX&PID_THXSVC"],
            &service_inf,
        ),
        node("apo", "codec", &[r"SWC\VEN_THX&CID_THXAPO"], &apo_inf),
    ];

    let evidence = evaluate(&files, profile, &nodes, &service, Some(&apo));
    assert!(evidence.trusted, "{:?}", evidence.error);
    let calls = files.calls.take();
    assert_eq!(calls[0].1, [service_inf, service.clone()]);
    assert_eq!(calls[1].1, [apo_inf, apo.clone()]);

    // A signed but unrelated registered DLL is not the admitted APO.
    let unrelated = r"C:\Windows\System32\unrecognized.dll".to_owned();
    files
        .contents
        .insert(unrelated.clone(), "signed but unrelated".into());
    let evidence = evaluate(&files, profile, &nodes, &service, Some(&unrelated));
    assert_eq!(
        evidence.error.as_deref(),
        Some("The registered legacy THX APO does not match the admitted API contract.")
    );
    for registered in [
        None,
        Some(""),
        Some(r"C:\Windows\System32\THXOutAPO-SSE2-v2.6.dll"),
    ] {
        let evidence = evaluate(&files, profile, &nodes, &service, registered);
        assert_eq!(
            evidence.error.as_deref(),
            Some("The registered legacy THX APO is unavailable."),
            "{registered:?}"
        );
    }
    // The V4 contracts do not bind a legacy stack.
    let evidence = evaluate(&files, &PROFILES[1], &nodes, &service, Some(&apo));
    assert!(!evidence.trusted);
}
