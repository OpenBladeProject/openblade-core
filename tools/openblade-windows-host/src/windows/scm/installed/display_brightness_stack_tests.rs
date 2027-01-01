//! The stack rows against managed's (the `stacks` section of
//! `tests/data/display-brightness-hid-vectors.json`), and each row's admission
//! over scripted device trees, a mix of the two models' devices included. No
//! Windows call is reached.

use openblade_domain::model::{self, served::NATIVE_SERVED};
use serde_json::Value;

use super::*;

const VECTORS: &str = include_str!("../../../../tests/data/display-brightness-hid-vectors.json");
const ROWS: [&Stack; 2] = [&RZ09_0581, &RZ09_0528];
const PRODUCTS: [&str; 2] = ["02E0", "02C6"];

fn product(stack: &Stack) -> &str {
    let (_, tail) = stack.control_prefix.split_once("PID_").unwrap();
    &tail[..4]
}

fn trusted() -> Package {
    Package::Trusted {
        identity: "package".into(),
    }
}

fn rejected(message: &str) -> Package {
    Package::Rejected {
        installed: true,
        stage: "ServiceBinding",
        reason: "rejected",
        message: message.into(),
    }
}

/// What one device answers; a read that is not reached is not scripted.
#[derive(Clone)]
struct Node {
    instance: String,
    service: Result<String, String>,
    /// The instance ID of the one ancestor above it.
    ancestor: Result<String, String>,
    package: Package,
}

impl Node {
    fn has_ancestor(&self, prefix: &str) -> Result<bool, String> {
        let ancestor = self.ancestor.clone()?;
        Ok(starts_with_ordinal_ignoring_case(&ancestor, prefix))
    }
}

fn control_node(device: &str, ancestor: &str) -> Node {
    Node {
        instance: format!(r"RZCONTROL\VID_1532&PID_{device}&MI_00\7&1&0"),
        service: Ok("RzCommon".into()),
        ancestor: Ok(format!(r"USB\VID_1532&PID_{ancestor}&MI_02\6&2&0")),
        package: trusted(),
    }
}

fn consumer_node(device: &str, service: &str, ancestor: &str) -> Node {
    Node {
        instance: format!(r"RZVIRTUAL\VID_1532&PID_{device}&MI_00&COL03\8&3&0"),
        service: Ok(format!("RzDev_{}", service.to_ascii_lowercase())),
        ancestor: Ok(format!(r"USB\VID_1532&PID_{ancestor}&MI_01\6&4&0")),
        package: trusted(),
    }
}

/// The verdict and the package captures it asked for.
fn control(stack: &Stack, node: &Node) -> (Result<bool, String>, Vec<(String, String)>) {
    let mut captures = Vec::new();
    let verdict = stack.control(
        &node.instance,
        || node.service.clone(),
        |prefix| node.has_ancestor(prefix),
        |service, hardware_id| {
            captures.push((service.to_owned(), hardware_id.to_owned()));
            node.package.clone()
        },
    );
    (verdict, captures)
}

/// Managed `ValidateVirtualConsumerDevice` over `nodes`.
fn consumer(stack: &Stack, nodes: &[Node]) -> (WriteResult, Vec<(String, String)>) {
    let mut search = Search::default();
    let mut captures = Vec::new();
    for node in nodes {
        let verdict = stack.consumer(
            &mut search,
            &node.instance,
            || node.service.clone(),
            |prefix| node.has_ancestor(prefix),
            |service, hardware_id| {
                captures.push((service.to_owned(), hardware_id.to_owned()));
                node.package.clone()
            },
        );
        if let Some(verdict) = verdict {
            return (verdict, captures);
        }
    }
    (search.consumer_verdict(), captures)
}

#[test]
fn rows_are_managed_stacks() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let rows = vectors["stacks"].as_array().unwrap();
    assert_eq!(rows.len(), ROWS.len());
    for (row, stack) in rows.iter().zip(ROWS) {
        let text = |name: &str| row[name].as_str().unwrap();
        assert_eq!(stack.model, text("name"));
        assert_eq!(product(stack), text("productId"));
        assert_eq!(CONTROL_SERVICE, text("controlService"));
        assert_eq!(stack.control_prefix, text("controlInstancePrefix"));
        assert_eq!(stack.control_ancestor, text("controlAncestorPrefix"));
        assert_eq!(stack.consumer_prefix, text("consumerInstancePrefix"));
        assert_eq!(stack.consumer_ancestor, text("consumerAncestorPrefix"));
        assert_eq!(stack.consumer_service, text("consumerService"));
        // Managed forms both hardware IDs inline; its recording test pins
        // them in the source.
        assert_eq!(CONTROL_HARDWARE_ID, r"RAZER\DeviceContol");
        assert_eq!(
            stack.consumer_hardware_id,
            text("consumerInstancePrefix").trim_end_matches('\\')
        );
        let contract = u16::from_str_radix(text("productId"), 16)
            .ok()
            .and_then(|id| model::find(stack.model, id));
        assert!(
            contract.is_some(),
            "{} is not an admitted identity",
            stack.model
        );
    }
}

/// A product build cannot name the RZ09-0528 row at all. This fails any
/// build in which the Service's choice is a model it does not serve.
#[test]
fn the_service_chooses_the_stack_of_a_served_model() {
    let chosen = super::super::STACK;
    assert!(
        NATIVE_SERVED
            .iter()
            .any(|served| served.model == chosen.model
                && format!("{:04X}", served.product_id) == product(chosen)),
        "{} is not served",
        chosen.model
    );
}

/// Every device and ancestor of the tree taken from either model: a row
/// admits the one tree that is wholly its own.
#[test]
fn no_row_admits_a_member_of_the_other_model() {
    for stack in ROWS {
        let own = product(stack);
        let mut admitted = 0;
        for bits in 0..32_usize {
            let pick = |bit: usize| PRODUCTS[(bits >> bit) & 1];
            let [device, ancestor, virtual_device, service, virtual_ancestor] =
                [0, 1, 2, 3, 4].map(pick);
            let (control, _) = control(stack, &control_node(device, ancestor));
            let (consumer, _) = consumer(
                stack,
                &[consumer_node(virtual_device, service, virtual_ancestor)],
            );
            let whole = [device, ancestor, virtual_device, service, virtual_ancestor]
                .iter()
                .all(|member| *member == own);
            assert_eq!(
                control == Ok(true) && consumer == WriteResult::applied(),
                whole,
                "{} with {device} {ancestor} {virtual_device} {service} {virtual_ancestor}",
                stack.model
            );
            // Each endpoint on its own, so neither hides the other's check.
            assert_eq!(control == Ok(true), device == own && ancestor == own);
            assert_eq!(
                consumer == WriteResult::applied(),
                virtual_device == own && service == own && virtual_ancestor == own
            );
            admitted += usize::from(whole);
        }
        assert_eq!(admitted, 1);
    }
}

#[test]
fn a_control_device_answers_as_managed_does() {
    let stack = &RZ09_0581;
    let node = control_node("02E0", "02E0");
    assert_eq!(
        control(stack, &node),
        (
            Ok(true),
            vec![("RzCommon".into(), r"RAZER\DeviceContol".into())]
        )
    );

    // Windows identifiers compare without case.
    let mut lower = node.clone();
    lower.instance = lower.instance.to_ascii_lowercase();
    lower.service = Ok("rzcommon".into());
    assert_eq!(control(stack, &lower).0, Ok(true));

    // Another device is not read at all.
    let mut other = control_node("02C6", "02C6");
    other.service = Err("unread".into());
    assert_eq!(control(stack, &other), (Ok(false), vec![]));

    let failed = |change: &dyn Fn(&mut Node), reason: &str, captured: usize| {
        let mut node = control_node("02E0", "02E0");
        change(&mut node);
        let (verdict, captures) = control(stack, &node);
        assert_eq!(verdict, Err(reason.to_owned()));
        assert_eq!(captures.len(), captured, "{reason}");
    };
    failed(&|node| node.service = Err("denied".into()), "denied", 0);
    failed(
        &|node| node.service = Ok("RzCommon2".into()),
        "The exact Razer control device uses unexpected service 'RzCommon2'.",
        0,
    );
    failed(
        &|node| node.ancestor = Err("no parent".into()),
        "no parent",
        0,
    );
    failed(
        &|node| node.ancestor = Ok(r"USB\VID_1532&PID_02E0&MI_01\1".into()),
        "The Razer control interface has no admitted physical-device ancestor.",
        0,
    );
    failed(&|node| node.package = rejected("untrusted"), "untrusted", 1);
}

#[test]
fn a_consumer_search_answers_as_managed_does() {
    let stack = &RZ09_0581;
    let node = consumer_node("02E0", "02E0", "02E0");
    let capture = vec![(
        "RzDev_02e0".to_owned(),
        r"RZVIRTUAL\VID_1532&PID_02E0&MI_00&COL03".to_owned(),
    )];
    assert_eq!(
        consumer(stack, std::slice::from_ref(&node)),
        (WriteResult::applied(), capture.clone())
    );
    let mut lower = node.clone();
    lower.instance = lower.instance.to_ascii_lowercase();
    lower.service = Ok("RZDEV_02E0".into());
    assert_eq!(consumer(stack, &[lower]).0, WriteResult::applied());

    // The other model's consumer is absent to this row, not a failure.
    let mut other = consumer_node("02C6", "02C6", "02C6");
    other.service = Err("unread".into());
    assert_eq!(
        consumer(stack, std::slice::from_ref(&other)),
        (WriteResult::unavailable(None), vec![])
    );
    // It does not end the search either.
    assert_eq!(
        consumer(stack, &[other, node.clone()]),
        (WriteResult::applied(), capture.clone())
    );

    let mut untrusted = node.clone();
    untrusted.package = rejected("untrusted");
    assert_eq!(
        consumer(stack, &[untrusted, node.clone()]),
        (WriteResult::unavailable(Some("untrusted".into())), capture)
    );

    const UNPROVEN: &str =
        "The exact Razer virtual Consumer Control device failed identity validation.";
    let failed = |change: &dyn Fn(&mut Node), reason: &str| {
        let mut node = consumer_node("02E0", "02E0", "02E0");
        change(&mut node);
        assert_eq!(
            consumer(stack, &[node]),
            (WriteResult::failed(Some(reason.to_owned())), vec![])
        );
    };
    failed(&|node| node.service = Err("denied".into()), "denied");
    failed(&|node| node.service = Ok("RzCommon".into()), UNPROVEN);
    failed(&|node| node.ancestor = Err("no parent".into()), "no parent");
    failed(
        &|node| node.ancestor = Ok(r"USB\VID_1532&PID_02E0&MI_02\1".into()),
        UNPROVEN,
    );
}
