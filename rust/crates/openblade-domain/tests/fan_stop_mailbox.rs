//! The public mailbox surface: the reviewed contract catalog against the
//! managed vectors, and the direct-duty operation driving an owned Stop and
//! its Auto handback through the typed mailbox over a simulated controller.
//!
//! `FanStopMailboxNativeVectorsTests` records managed `FanStopModelContract`;
//! the transaction rows replay in the crate's own mailbox tests, where the
//! transaction is reachable.
#![cfg(feature = "fan-stop")]
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::duty::{
    Boundary, Disposition, Duties, DutyOperation, Raised, ReadResult, TransferOutcome, WriteResult,
};
use openblade_domain::fan_stop::journal::{
    Checkpoint, DutyFailure, MailboxRequest, MailboxResult, Mutation, Observation, Owner,
    PortResult, port_effect, profile,
};
use openblade_domain::fan_stop::mailbox::{
    AutoStep, BytePort, Interrupt, Ledger, Mailbox, MailboxField, Options, Pacing, PortRaised,
    Prerequisites, Release, StopStep, published_commands,
};
use openblade_domain::fan_stop::reservation::OperationId;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/fan-stop-mailbox-vectors.json"
);

fn contract_json(contract: &Contract) -> Value {
    let (major, minor) = contract.ec_version();
    json!({
        "model": contract.model(),
        "productId": contract.product_id(),
        "productName": contract.product_name(),
        "firmwareIdentity": contract.firmware_identity(),
        "ecVersion": [major, minor],
        "firmwareSha256": contract.firmware_sha256(),
        "contractSha256": contract.contract_sha256(),
        "physicallyValidated": contract.physically_validated(),
        "boardSsid": contract.board_ssid(),
        "deviceIdentity": contract.device_identity(),
    })
}

#[test]
fn contracts_match_the_managed_catalog() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let rows = vectors["contracts"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let native: Vec<Value> = Contract::ALL.iter().map(contract_json).collect();
    assert_eq!(rows[0]["contracts"], Value::Array(native));
}

#[test]
fn contracts_are_selected_only_by_exact_model_and_firmware() {
    let selected = Contract::for_firmware("RZ09-0581", (1, 4)).unwrap();
    assert_eq!(selected.firmware_identity(), "SO6120-EC1.04");
    assert_eq!(selected.vendor_id(), 0x1532);
    assert!(Contract::for_firmware("RZ09-0581", (1, 5)).is_none());
    assert!(Contract::for_firmware("RZ09-0528", (1, 4)).is_none());
    assert!(Contract::for_firmware("RZ09-0484", (1, 7)).is_none());
    let rz09_0483: Vec<_> = Contract::for_profile("RZ09-0483", 0x029F, "Blade 16 - RZ09-0483")
        .map(Contract::board_ssid)
        .collect();
    assert_eq!(rz09_0483, [Some(0x3006), Some(0x3009)]);
    assert_eq!(
        Contract::for_profile("RZ09-0483", 0x029F, "Blade 16 - RZ09-0581").count(),
        0
    );
    assert_eq!(
        Contract::for_profile("RZ09-0427", 0x028C, "Blade 14 (2022) - RZ09-0427").count(),
        2
    );
    let evidence = selected.evidence();
    assert_eq!(evidence.device_identity, "RZ09-0581/1532:02E0");
    assert_eq!(evidence.firmware_identity, "SO6120-EC1.04");
    assert_eq!(evidence.contract_sha256, selected.contract_sha256());
    assert_eq!(evidence.firmware_sha256, selected.firmware_sha256());
}

/// A controller that completes each command at once. Actual duty follows
/// staging while the direct-duty selector is active.
struct Controller {
    mailbox: [u8; 256],
    registers: [u8; 256],
    index: u8,
    publishes: usize,
    /// This publish returns a lost result after performing.
    ambiguous_publish: Option<usize>,
    /// The publish that wrote the direct-duty selector.
    selector_publish: Option<usize>,
    /// Fan 1's actual duty reads this whatever its staging.
    stuck_actual: Option<u8>,
    calls: usize,
    releases: usize,
}

impl Controller {
    fn baseline() -> Self {
        let mut controller = Self {
            mailbox: [0; 256],
            registers: [0; 256],
            index: 0,
            publishes: 0,
            ambiguous_publish: None,
            selector_publish: None,
            stuck_actual: None,
            calls: 0,
            releases: 0,
        };
        for (register, value) in [
            (0xF0, 0x11),
            (0xB8, 10),
            (0xB9, 20),
            (0xB2, 183),
            (0xB0, 50),
            (0xB1, 60),
            (0x08, 21),
            (0x09, 22),
            (0x06, 1),
        ] {
            controller.registers[register] = value;
        }
        controller
    }

    fn publish(&mut self, command: u8) {
        let target = usize::from(self.mailbox[0x91]);
        if command == 0xA1 {
            self.registers[target] = self.mailbox[0xA0];
            if target == 0x1A && self.mailbox[0xA0] == 0xFE {
                self.selector_publish = Some(self.publishes);
            }
        }
        let direct = self.registers[0x1A] == 0xFE;
        self.registers[0xB0] =
            self.stuck_actual
                .unwrap_or(if direct { self.registers[0xB8] } else { 50 });
        self.registers[0xB1] = if direct { self.registers[0xB9] } else { 60 };
        if command == 0xA0 {
            self.mailbox[0xA0] = self.registers[target];
        }
        self.mailbox[0x94] = 0x80;
        self.mailbox[0x93] = 0;
    }
}

#[derive(Clone)]
struct Shared(Rc<RefCell<Controller>>);

const fn performed(value: u8, bytes_returned: u32) -> PortResult {
    PortResult {
        succeeded: true,
        bytes_returned,
        value,
        native_error: 0,
        effect: port_effect::PERFORMED,
    }
}

impl BytePort for Shared {
    fn select(&mut self, field: MailboxField, _: Duration) -> Result<PortResult, PortRaised> {
        let mut controller = self.0.borrow_mut();
        controller.calls += 1;
        controller.index = field.index();
        Ok(performed(0, 10))
    }

    fn read(&mut self, _: Duration) -> Result<PortResult, PortRaised> {
        let mut controller = self.0.borrow_mut();
        controller.calls += 1;
        let value = controller.mailbox[usize::from(controller.index)];
        Ok(performed(value, 1))
    }

    fn write(&mut self, value: u8, _: Duration) -> Result<PortResult, PortRaised> {
        let mut controller = self.0.borrow_mut();
        controller.calls += 1;
        let index = usize::from(controller.index);
        controller.mailbox[index] = value;
        if index != 0x93 {
            return Ok(performed(0, 10));
        }
        controller.publishes += 1;
        controller.publish(value);
        if controller.ambiguous_publish == Some(controller.publishes) {
            return Ok(PortResult {
                succeeded: false,
                bytes_returned: 0,
                value: 0,
                native_error: 1167,
                effect: port_effect::MAY_HAVE_PERFORMED,
            });
        }
        Ok(performed(0, 10))
    }

    fn release(self) -> Release {
        self.0.borrow_mut().releases += 1;
        Release::Closed
    }
}

/// The session side: an always-admitting journal and a still clock.
#[derive(Default)]
struct Session {
    next_id: u64,
    outcomes: Vec<TransferOutcome>,
    prepares: usize,
    publications: usize,
    /// Every prepare is refused, so each command is known unsent.
    refuse_prepare: bool,
}

impl Prerequisites for Session {
    fn request_id(&mut self) -> OperationId {
        self.next_id += 1;
        OperationId::parse(&format!("00000000-0000-0000-0000-{:012x}", self.next_id)).unwrap()
    }
    fn prepare(&mut self, _: &MailboxRequest) -> Result<bool, Interrupt> {
        self.prepares += 1;
        Ok(!self.refuse_prepare)
    }
    fn admit_publication(&mut self, _: &MailboxRequest) -> Result<bool, Interrupt> {
        self.publications += 1;
        Ok(true)
    }
}

impl Ledger for Session {
    fn begin(&mut self, _: &MailboxRequest) -> Result<bool, Raised> {
        Ok(true)
    }
    fn finish(&mut self, _: &MailboxResult, outcome: TransferOutcome) -> Result<(), Raised> {
        self.outcomes.push(outcome);
        Ok(())
    }
}

impl Pacing for Session {
    fn now(&mut self) -> i64 {
        0
    }
    fn cancelled(&mut self) -> bool {
        false
    }
    fn wait(&mut self, _: Duration) -> Result<(), Interrupt> {
        Ok(())
    }
}

/// The duty boundary a guardian session builds over the mailbox: every
/// claim and record admitted, each write mapped to its Stop or Auto step.
struct Guardian {
    mailbox: Mailbox<Shared>,
    session: Session,
    pacing: Session,
    owner: Owner,
    sequence: i64,
    restoring: bool,
    calls: Calls,
    fences: Vec<DutyFailure>,
}

/// The duty boundary calls a test counts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Calls {
    claims: usize,
    observations: usize,
    intents: usize,
    submissions: usize,
    checkpoints: usize,
}

impl Boundary for Guardian {
    fn cancelled(&mut self) -> bool {
        false
    }
    fn claim_entry(&mut self, _: &Owner, _: i32) -> Result<bool, Raised> {
        Ok(true)
    }
    fn claim_exit(&mut self, _: &Checkpoint) -> Result<bool, Raised> {
        self.calls.claims += 1;
        self.restoring = true;
        Ok(true)
    }
    fn read_duty(&mut self) -> Result<ReadResult, Raised> {
        self.calls.observations += 1;
        let read = self.mailbox.read_duty(&mut self.session, &mut self.pacing);
        self.sequence += 1;
        Ok(ReadResult {
            disposition: read.disposition,
            observation: read
                .snapshot
                .map(|timed| timed.observe(self.owner.clone(), self.sequence)),
        })
    }
    fn record_intent(&mut self, _: &Owner, _: &Mutation, _: &Observation) -> Result<bool, Raised> {
        self.calls.intents += 1;
        Ok(true)
    }
    fn admit_write(&mut self, _: &Owner, _: &Mutation) -> Result<bool, Raised> {
        Ok(true)
    }
    fn submit(&mut self, mutation: &Mutation, _: &Observation) -> Result<WriteResult, Raised> {
        self.calls.submissions += 1;
        let (session, pacing) = (&mut self.session, &mut self.pacing);
        Ok(if self.restoring {
            let step = AutoStep::for_mutation(mutation.register, mutation.value).ok_or(Raised)?;
            self.mailbox.auto(step, session, pacing)
        } else {
            let step = StopStep::for_mutation(mutation.register, mutation.value).ok_or(Raised)?;
            self.mailbox.stop(step, session, pacing)
        })
    }
    fn record_not_submitted(
        &mut self,
        _: &Owner,
        _: &Mutation,
        _: DutyFailure,
    ) -> Result<bool, Raised> {
        Ok(true)
    }
    fn record_checkpoint(&mut self, _: &Checkpoint) -> Result<bool, Raised> {
        self.calls.checkpoints += 1;
        Ok(true)
    }
    fn record_fence(&mut self, _: &Owner, reason: DutyFailure) -> Result<bool, Raised> {
        self.fences.push(reason);
        Ok(true)
    }
}

fn guardian(controller: &Shared) -> DutyOperation<Guardian> {
    let contract = Contract::for_firmware("RZ09-0581", (1, 4)).unwrap();
    let id =
        |value: u64| OperationId::parse(&format!("00000000-0000-0000-0000-{value:012x}")).unwrap();
    let owner = Owner {
        operation_id: id(1),
        device_identity: contract.device_identity(),
        firmware_evidence: contract.firmware_identity().into(),
        controller_session: id(2),
    };
    let boundary = Guardian {
        mailbox: Mailbox::new(contract, controller.clone(), Options::DEFAULT),
        session: Session::default(),
        pacing: Session::default(),
        owner: owner.clone(),
        sequence: 0,
        restoring: false,
        calls: Calls::default(),
        fences: Vec::new(),
    };
    DutyOperation::new(owner, boundary, false)
}

#[test]
fn an_owned_stop_and_its_auto_handback_run_through_the_typed_mailbox() {
    let controller = Shared(Rc::new(RefCell::new(Controller::baseline())));
    let baseline = controller.0.borrow().registers;
    let mut operation = guardian(&controller);
    let entry = operation.enter(profile::BALANCED, Duties::STOP, 2);
    assert_eq!(entry.failure, DutyFailure::None);
    assert!(entry.direct_entry_confirmed);
    assert!(entry.permission_enabled_confirmed);
    {
        let registers = controller.0.borrow().registers;
        assert_eq!(
            [
                registers[0x1A],
                registers[0xF0],
                registers[0xB8],
                registers[0xB9]
            ],
            [0xFE, 0x51, 0, 0]
        );
        assert_eq!([registers[0xB0], registers[0xB1]], [0, 0]);
    }
    let exit = operation.restore();
    assert_eq!(exit.failure, DutyFailure::None);
    assert!(exit.normal_mode_observed && exit.cleanup_confirmed);
    assert!(exit.permission_restored_confirmed);
    assert_eq!(controller.0.borrow().registers, baseline);
    let guardian = operation.into_boundary();
    assert!(
        guardian
            .session
            .outcomes
            .iter()
            .all(|outcome| *outcome == TransferOutcome::Completed)
    );
    let evidence = guardian.mailbox.evidence();
    // Four Stop writes and four Auto writes, each an A1 and its A0.
    assert_eq!(evidence.mutations_possibly_submitted, 16);
    assert!(!evidence.native_ambiguity);
    assert_eq!(guardian.mailbox.fence(), None);
    assert_eq!(guardian.mailbox.close(), Release::Closed);
    assert_eq!(controller.0.borrow().releases, 1);
}

#[test]
fn an_ambiguous_selector_publish_fences_the_operation_and_the_mailbox() {
    let controller = Shared(Rc::new(RefCell::new(Controller::baseline())));
    // A clean probe run finds the FE selector's A1 among the entry's publishes.
    let probe = Shared(Rc::new(RefCell::new(Controller::baseline())));
    assert_eq!(
        guardian(&probe)
            .enter(profile::BALANCED, Duties::STOP, 2)
            .failure,
        DutyFailure::None
    );
    let selector_publish = probe.0.borrow().selector_publish;
    controller.0.borrow_mut().ambiguous_publish = Some(selector_publish.unwrap());
    let mut operation = guardian(&controller);
    let entry = operation.enter(profile::BALANCED, Duties::STOP, 2);
    assert_eq!(entry.failure, DutyFailure::CommandUnresolved);
    assert!(entry.commands_fenced);
    assert!(entry.permission_enabled_confirmed);
    assert!(!entry.direct_entry_confirmed);
    let last = entry.writes.last().unwrap();
    assert_eq!(last.disposition, Disposition::Unresolved);
    assert_eq!(
        last.transaction
            .as_ref()
            .unwrap()
            .commands_possibly_submitted,
        1
    );
    assert!(operation.fenced());
    let calls = controller.0.borrow().calls;
    assert_eq!(operation.restore().failure, DutyFailure::AlreadyUsed);
    assert_eq!(controller.0.borrow().calls, calls);
    let guardian = operation.into_boundary();
    assert_eq!(
        guardian.mailbox.fence(),
        Some(DutyFailure::CommandUnresolved)
    );
    drop(guardian);
    assert_eq!(controller.0.borrow().releases, 1);
}

/// Managed `So6120OwnedStopSession.VerifyOwnedStop`: one expected-controls
/// snapshot that must show zero actual duty with FE active; anything else
/// fences the owned Stop. Before a checkpoint exists nothing is read.
#[test]
fn an_owned_stop_is_verified_by_one_snapshot_and_fences_on_change() {
    let controller = Shared(Rc::new(RefCell::new(Controller::baseline())));
    let mut operation = guardian(&controller);
    let unverifiable = operation.verify_owned_stop();
    assert_eq!(unverifiable.disposition, Disposition::Unresolved);
    assert_eq!(controller.0.borrow().calls, 0);
    assert!(!operation.fenced());

    let entry = operation.enter(profile::BALANCED, Duties::STOP, 2);
    assert!(entry.success() && entry.direct_entry_confirmed);
    let verified = operation.verify_owned_stop();
    assert_eq!(verified.disposition, Disposition::Confirmed);
    let snapshot = verified.observation.unwrap().snapshot;
    assert_eq!((snapshot.actual1, snapshot.actual2), (0, 0));
    assert!(!operation.fenced());

    // Duty returns behind the owner: the read is confirmed, the state is
    // not the owned Stop, and the operation fences without any write.
    controller.0.borrow_mut().registers[0xB8] = 30;
    let changed = operation.verify_owned_stop();
    assert_eq!(changed.disposition, Disposition::Unresolved);
    assert!(operation.fenced());
    assert_eq!(operation.boundary().fences, [DutyFailure::StateChanged]);
    assert_eq!(operation.restore().failure, DutyFailure::AlreadyUsed);
    // Nothing was written back: FE and the changed staging remain.
    let registers = controller.0.borrow().registers;
    assert_eq!([registers[0x1A], registers[0xB8]], [0xFE, 30]);
}

/// `VerifyOwnedStop`'s wrong-state arm: the owned controls with FE still
/// active, but a fan running, fence `StateChanged` without any write.
#[test]
fn an_owned_stop_with_running_duty_fences_state_changed() {
    let controller = Shared(Rc::new(RefCell::new(Controller::baseline())));
    let mut operation = guardian(&controller);
    assert!(
        operation
            .enter(profile::BALANCED, Duties::STOP, 2)
            .direct_entry_confirmed
    );
    controller.0.borrow_mut().stuck_actual = Some(30);
    let selector = controller.0.borrow().selector_publish;
    let verified = operation.verify_owned_stop();
    assert_eq!(verified.disposition, Disposition::Unresolved);
    assert!(verified.observation.is_none());
    assert!(operation.fenced());
    assert_eq!(operation.boundary().fences, [DutyFailure::StateChanged]);
    let controller = controller.0.borrow();
    assert_eq!(controller.selector_publish, selector);
    assert_eq!(
        [controller.registers[0x1A], controller.registers[0xB8]],
        [0xFE, 0]
    );
}

/// `VerifyOwnedStop`'s catch-all arm: a verification read that is known
/// unsent still fences, as `CommandUnresolved`, and publishes nothing.
#[test]
fn an_unsent_verification_read_fences_command_unresolved() {
    let controller = Shared(Rc::new(RefCell::new(Controller::baseline())));
    let mut operation = guardian(&controller);
    assert!(
        operation
            .enter(profile::BALANCED, Duties::STOP, 2)
            .direct_entry_confirmed
    );
    operation.boundary_mut().session.refuse_prepare = true;
    let publishes = controller.0.borrow().publishes;
    let verified = operation.verify_owned_stop();
    assert_eq!(verified.disposition, Disposition::Unresolved);
    assert!(operation.fenced());
    assert_eq!(
        operation.boundary().fences,
        [DutyFailure::CommandUnresolved]
    );
    assert_eq!(controller.0.borrow().publishes, publishes);
}

/// The restore makes exactly the calls [`DutyOperation::restore_calls`]
/// prices when every owned field changes, and each of its transfers
/// publishes the commands `mailbox::published_commands` counts: the shape
/// an owner prices to keep Auto journalable.
#[test]
fn a_restore_makes_the_calls_its_owner_prices() {
    let controller = Shared(Rc::new(RefCell::new(Controller::baseline())));
    let mut operation = guardian(&controller);
    assert!(
        operation
            .enter(profile::BALANCED, Duties::STOP, 2)
            .success()
    );
    let guardian = operation.boundary_mut();
    guardian.calls = Calls::default();
    let (prepares, publications) = (guardian.session.prepares, guardian.session.publications);
    assert_eq!(operation.restore().failure, DutyFailure::None);
    let priced = operation.restore_calls();
    let guardian = operation.boundary();
    assert_eq!(
        guardian.calls,
        Calls {
            claims: priced.claims,
            observations: priced.observations,
            intents: priced.intents,
            submissions: priced.submissions,
            checkpoints: priced.checkpoints,
        }
    );
    let commands =
        priced.observations * guardian.mailbox.snapshot_commands() * published_commands(false)
            + priced.submissions * published_commands(true);
    assert_eq!(guardian.session.prepares - prepares, commands);
    assert_eq!(guardian.session.publications - publications, commands);
}

/// A refused owned-Stop entry (managed `EnterStopped` when entry admission
/// declines) reports its failure with no checkpoint and no command.
#[test]
fn a_declined_entry_reports_its_failure_without_a_command() {
    let controller = Shared(Rc::new(RefCell::new(Controller::baseline())));
    let operation = guardian(&controller);
    let declined = operation.declined(DutyFailure::AdmissionRefused);
    assert_eq!(declined.failure, DutyFailure::AdmissionRefused);
    assert!(!declined.success());
    assert!(declined.cleanup_checkpoint.is_none());
    assert!(!declined.commands_fenced && !declined.direct_entry_confirmed);
    assert!(declined.writes.is_empty() && declined.observations.is_empty());
    assert_eq!(controller.0.borrow().calls, 0);
}
