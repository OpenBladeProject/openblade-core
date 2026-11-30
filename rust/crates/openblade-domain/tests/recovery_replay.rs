use openblade_domain::recovery::*;
use serde_json::Value;

const FIXTURE: &str =
    include_str!("../../../../tests/OpenBlade.Service.Tests/WindowsReplay/v1/service-runtime.json");
const REVISION: JournalRevision = [0x21; 32];
const REPLACEMENT: JournalRevision = [0x42; 32];
const IDENTITY: &str = "synthetic-device";
const FUNCTION_KEYS: LaptopValue = LaptopValue::FunctionKeyPrimary(FunctionKeyMode::FunctionKeys);

fn laptop_journal(revision: JournalRevision, entries: &[PendingEntry]) -> LaptopJournal<'_> {
    LaptopJournal::Valid {
        identity: IDENTITY,
        revision,
        entries,
    }
}

const MICROPHONE: LaptopValue = LaptopValue::MicrophoneMuteIndicator(true);
const GAMING: LaptopValue = LaptopValue::GamingMode(true);

/// The single entry a settlement leaves in place of `requested`'s intent.
fn settle(id: &str, batch: LaptopSettlement, requested: LaptopValue) -> Option<PendingEntry> {
    assert_eq!(batch.expected_revision, REVISION, "{id}");
    assert_eq!(batch.changes[1..], [None; 3], "{id}");
    let change = batch.changes[0].unwrap();
    assert_eq!(change.requested, requested, "{id}");
    match change.change {
        EntryChange::Remove => None,
        EntryChange::KeepTombstone => Some(PendingEntry {
            requested,
            reconciliation_required: false,
        }),
    }
}

#[test]
fn laptop_recovery_matches_managed_executor() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    for case in fixture["laptopRecovery"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let input = &case["input"];
        let expected = &case["expected"];
        let requested = match input["requested"].as_str().unwrap() {
            "FunctionKeys" => FUNCTION_KEYS,
            "Microphone" => MICROPHONE,
            other => panic!("{id}: unexpected request {other}"),
        };
        let readback = LaptopReadback {
            function_key_primary: input["readback"].as_str().map(|mode| match mode {
                "FunctionKeys" => FunctionKeyMode::FunctionKeys,
                "MultimediaKeys" => FunctionKeyMode::MultimediaKeys,
                other => panic!("{id}: unexpected readback {other}"),
            }),
            ..LaptopReadback::default()
        };
        let action = input["action"].as_str().unwrap();
        // A restart finds the blocking form every earlier release saved, also
        // for the indicator. A live attempt saves the write-ahead entry, which
        // is advisory for the write-only indicator.
        let saved = if action == "Restart" {
            PendingEntry {
                requested,
                reconciliation_required: true,
            }
        } else {
            PendingEntry::write_ahead(requested)
        };
        assert_eq!(saved.blocks_writes(), !requested.is_write_only(), "{id}");
        let entries = [saved];
        let remaining = match action {
            "Restart" => match plan_laptop_recovery(
                laptop_journal(REVISION, &entries),
                input["identity"].as_str(),
                None,
            ) {
                LaptopRecoveryPlan::ReadOnly(plan) => match plan.finish(readback) {
                    Some(batch) => settle(id, batch, requested),
                    None => Some(saved),
                },
                LaptopRecoveryPlan::Pause(reason) => {
                    assert!(!requested.is_write_only(), "{id}: {reason:?}");
                    Some(saved)
                }
                // Only the write-only indicator has nothing to read.
                LaptopRecoveryPlan::NoPendingEntries => {
                    assert!(requested.is_write_only(), "{id}");
                    Some(saved)
                }
                other => panic!("{id}: unexpected plan {other:?}"),
            },
            "Acknowledged" | "CanceledDuring" | "Indeterminate" => {
                let completion = if action == "Acknowledged" {
                    LiveCompletion::Acknowledged(readback)
                } else {
                    LiveCompletion::MayHaveSubmitted
                };
                match complete_laptop_intent(REVISION, requested, completion) {
                    IntentCompletion::Settle(batch) => {
                        assert_eq!(
                            batch.changes[0].unwrap().observed,
                            readback
                                .function_key_primary
                                .map(LaptopValue::FunctionKeyPrimary),
                            "{id}"
                        );
                        settle(id, batch, requested)
                    }
                    IntentCompletion::Pending(reason) => {
                        let expected_reason = if action == "Acknowledged" {
                            PauseReason::ReadbackUnavailable
                        } else {
                            PauseReason::PossibleSubmission
                        };
                        assert_eq!(reason, expected_reason, "{id}");
                        Some(saved)
                    }
                    IntentCompletion::Advisory => {
                        assert!(requested.is_write_only(), "{id}");
                        Some(saved)
                    }
                }
            }
            "CanceledBefore" => {
                let (loaded, held) = match input["cleanupRevision"].as_str().unwrap() {
                    "Intent" => (REVISION, saved),
                    "Replacement" => (
                        REPLACEMENT,
                        PendingEntry::write_ahead(LaptopValue::FunctionKeyPrimary(
                            FunctionKeyMode::MultimediaKeys,
                        )),
                    ),
                    other => panic!("{id}: unexpected cleanup revision {other}"),
                };
                match plan_laptop_recovery(
                    laptop_journal(loaded, &[held]),
                    Some(IDENTITY),
                    Some(REVISION),
                ) {
                    LaptopRecoveryPlan::StorageOnly(
                        NonSubmissionCleanup::RestorePriorDocument { expected_revision },
                    ) => {
                        assert_eq!(expected_revision, loaded, "{id}");
                        None
                    }
                    LaptopRecoveryPlan::StorageOnly(NonSubmissionCleanup::ForgetProof) => {
                        Some(held)
                    }
                    other => panic!("{id}: unexpected plan {other:?}"),
                }
            }
            other => panic!("{id}: unexpected action {other}"),
        };
        let journal = match remaining {
            None => "Removed",
            Some(entry) if entry.requested != requested => "Replacement",
            Some(entry) if entry.blocks_writes() => "Pending",
            Some(entry) if entry.requested.is_write_only() => "Advisory",
            Some(_) => "Tombstone",
        };
        assert_eq!(expected["journal"], journal, "{id}");
        // What the record left behind does to another control's write.
        let left = laptop_journal(REVISION, remaining.as_slice());
        let blocks_writes = expected["blocksWrites"].as_bool().unwrap();
        assert_eq!(
            check_laptop_journal_for_write(left, Some(IDENTITY), GAMING, true),
            if blocks_writes {
                Err(JournalWriteBlock::ReconciliationRequired)
            } else {
                Ok(JournalWriteBase::Loaded)
            },
            "{id}"
        );
    }
}

/// Write-only entries are advisory, the legacy blocking form included: they
/// plan no read and pause nothing, a newer request for the same control is
/// admitted to supersede them, and they keep their automatic-replay guard.
#[test]
fn write_only_entries_never_pause_writes() {
    assert_eq!(
        PendingEntry::write_ahead(MICROPHONE),
        PendingEntry {
            requested: MICROPHONE,
            reconciliation_required: false,
        }
    );
    assert!(PendingEntry::write_ahead(FUNCTION_KEYS).reconciliation_required);
    for legacy in [false, true] {
        let entry = PendingEntry {
            requested: MICROPHONE,
            reconciliation_required: legacy,
        };
        assert!(!entry.blocks_writes());
        let entries = [entry];
        let journal = laptop_journal(REVISION, &entries);
        assert_eq!(
            plan_laptop_recovery(journal, Some(IDENTITY), None),
            LaptopRecoveryPlan::NoPendingEntries
        );
        assert_eq!(
            plan_laptop_recovery(journal, None, None),
            LaptopRecoveryPlan::NoPendingEntries,
            "no identity is needed to read nothing"
        );
        for other in [GAMING, LaptopValue::MicrophoneMuteIndicator(false)] {
            assert_eq!(
                check_laptop_journal_for_write(journal, Some(IDENTITY), other, false),
                Ok(JournalWriteBase::Loaded)
            );
        }
        assert_eq!(
            check_laptop_journal_for_write(journal, Some(IDENTITY), MICROPHONE, true),
            Ok(JournalWriteBase::Loaded)
        );
        assert_eq!(
            check_laptop_journal_for_write(journal, Some(IDENTITY), MICROPHONE, false),
            Err(JournalWriteBlock::AutomaticReplay)
        );
    }
    // Beside a blocking readable entry, only the readable control is read.
    let entries = [
        PendingEntry {
            requested: MICROPHONE,
            reconciliation_required: true,
        },
        PendingEntry::write_ahead(FUNCTION_KEYS),
    ];
    let LaptopRecoveryPlan::ReadOnly(plan) =
        plan_laptop_recovery(laptop_journal(REVISION, &entries), Some(IDENTITY), None)
    else {
        panic!("expected a read-only plan");
    };
    assert!(plan.getters().eq([LaptopGetter::FunctionKeyPrimary]));
}

/// An uncertain indicator submission keeps its advisory entry without a
/// pause; an acknowledged one removes it with nothing observed.
#[test]
fn write_only_completion_is_advisory_until_acknowledged() {
    assert_eq!(
        complete_laptop_intent(REVISION, MICROPHONE, LiveCompletion::MayHaveSubmitted),
        IntentCompletion::Advisory
    );
    assert_eq!(
        complete_laptop_intent(
            REVISION,
            MICROPHONE,
            LiveCompletion::Acknowledged(LaptopReadback::default())
        ),
        IntentCompletion::Settle(LaptopSettlement {
            expected_revision: REVISION,
            changes: [
                Some(EntrySettlement {
                    requested: MICROPHONE,
                    observed: None,
                    change: EntryChange::Remove,
                }),
                None,
                None,
                None,
            ],
        })
    );
    assert_eq!(
        complete_laptop_intent(REVISION, FUNCTION_KEYS, LiveCompletion::MayHaveSubmitted),
        IntentCompletion::Pending(PauseReason::PossibleSubmission)
    );
}

/// A record of another identity that holds only write-only entries is
/// rebound to the fresh identity instead of refusing; one with any readable
/// entry, a tombstone included, still refuses.
#[test]
fn only_write_only_entries_yield_to_a_changed_identity() {
    let advisory = PendingEntry::write_ahead(MICROPHONE);
    let legacy = PendingEntry {
        reconciliation_required: true,
        ..advisory
    };
    for entries in [[advisory], [legacy]] {
        let journal = laptop_journal(REVISION, &entries);
        for explicit in [false, true] {
            assert_eq!(
                check_laptop_journal_for_write(
                    journal,
                    Some("another-device"),
                    MICROPHONE,
                    explicit
                ),
                Ok(JournalWriteBase::Rebound),
                "no retained entry can be replayed"
            );
        }
        assert_eq!(
            check_laptop_journal_for_write(journal, Some("another-device"), GAMING, true),
            Ok(JournalWriteBase::Rebound)
        );
    }
    let tombstone = PendingEntry {
        requested: FUNCTION_KEYS,
        reconciliation_required: false,
    };
    let mixed = [advisory, tombstone];
    assert_eq!(
        check_laptop_journal_for_write(
            laptop_journal(REVISION, &mixed),
            Some("another-device"),
            MICROPHONE,
            true
        ),
        Err(JournalWriteBlock::ExactIdentityUnavailable)
    );
}

/// A known non-submission of an advisory intent is cleaned up storage only,
/// as a blocking one is, though the advisory record pauses nothing.
#[test]
fn an_advisory_intent_known_unsubmitted_restores_the_prior_record() {
    let entries = [PendingEntry::write_ahead(MICROPHONE)];
    assert_eq!(
        plan_laptop_recovery(laptop_journal(REVISION, &entries), None, Some(REVISION)),
        LaptopRecoveryPlan::StorageOnly(NonSubmissionCleanup::RestorePriorDocument {
            expected_revision: REVISION,
        })
    );
}

#[test]
fn cleanup_has_precedence_even_if_no_record_can_be_read() {
    assert_eq!(
        plan_laptop_recovery(LaptopJournal::Paused, None, None),
        LaptopRecoveryPlan::Pause(PauseReason::JournalUnavailable)
    );
    assert_eq!(
        plan_laptop_recovery(LaptopJournal::Paused, None, Some(REVISION)),
        LaptopRecoveryPlan::StorageOnly(NonSubmissionCleanup::KeepProof)
    );
    assert_eq!(
        plan_laptop_recovery(LaptopJournal::Missing, None, Some(REVISION)),
        LaptopRecoveryPlan::StorageOnly(NonSubmissionCleanup::ForgetProof)
    );
}

#[test]
fn one_revision_batches_known_readbacks_and_leaves_unknown_entries_pending() {
    let requests = [
        LaptopValue::StartupAnimation(true),
        FUNCTION_KEYS,
        LaptopValue::MicrophoneMuteIndicator(true),
        LaptopValue::GamingMode(true),
    ];
    let entries = requests.map(|requested| PendingEntry {
        requested,
        reconciliation_required: true,
    });
    let LaptopRecoveryPlan::ReadOnly(plan) =
        plan_laptop_recovery(laptop_journal(REVISION, &entries), Some(IDENTITY), None)
    else {
        panic!("expected a read-only plan");
    };
    assert!(plan.getters().eq([
        LaptopGetter::StartupAnimation,
        LaptopGetter::FunctionKeyPrimary,
        LaptopGetter::GamingMode,
    ]));
    let batch = plan
        .finish(LaptopReadback {
            startup_animation: Some(true),
            function_key_primary: None,
            gaming_mode: Some(false),
        })
        .unwrap();
    assert_eq!(batch.expected_revision, REVISION);
    assert_eq!(
        batch.changes,
        [
            Some(EntrySettlement {
                requested: requests[0],
                observed: Some(requests[0]),
                change: EntryChange::Remove
            }),
            Some(EntrySettlement {
                requested: requests[3],
                observed: Some(LaptopValue::GamingMode(false)),
                change: EntryChange::KeepTombstone
            }),
            None,
            None,
        ]
    );
}

#[test]
fn pending_or_foreign_journal_cannot_pass_write_admission() {
    let entry = PendingEntry {
        requested: FUNCTION_KEYS,
        reconciliation_required: true,
    };
    let other = LaptopValue::GamingMode(true);
    let pending = [entry];
    let journal = laptop_journal(REVISION, &pending);
    assert_eq!(
        check_laptop_journal_for_write(journal, Some(IDENTITY), FUNCTION_KEYS, false),
        Err(JournalWriteBlock::ReconciliationRequired)
    );
    assert_eq!(
        check_laptop_journal_for_write(journal, Some(IDENTITY), other, true),
        Err(JournalWriteBlock::ReconciliationRequired)
    );
    let settled = [PendingEntry {
        reconciliation_required: false,
        ..entry
    }];
    let journal = laptop_journal(REVISION, &settled);
    assert_eq!(
        check_laptop_journal_for_write(journal, Some("another-device"), other, true),
        Err(JournalWriteBlock::ExactIdentityUnavailable)
    );
    assert_eq!(
        check_laptop_journal_for_write(journal, Some(IDENTITY), FUNCTION_KEYS, false),
        Err(JournalWriteBlock::AutomaticReplay)
    );
    assert_eq!(
        check_laptop_journal_for_write(journal, Some(IDENTITY), FUNCTION_KEYS, true),
        Ok(JournalWriteBase::Loaded)
    );
    assert_eq!(
        check_laptop_journal_for_write(journal, Some(IDENTITY), other, false),
        Ok(JournalWriteBase::Loaded)
    );
}

#[test]
fn thermal_completion_matches_managed_scoped_trace() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    for case in fixture["thermal"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let input = &case["input"];
        let expected = &case["expected"];
        let status = match input["result"].as_str().unwrap() {
            "Applied" => ScopedStatus::Applied,
            "Unchanged" => ScopedStatus::Unchanged,
            "Blocked" => ScopedStatus::Blocked,
            "Failed" => ScopedStatus::Failed,
            other => panic!("unexpected result {other}"),
        };
        let certainty = input["submissionCertainty"]
            .as_str()
            .map(|value| match value {
                "Indeterminate" => SubmissionCertainty::Indeterminate,
                "KnownNotApplied" => SubmissionCertainty::KnownNotApplied,
                other => panic!("unexpected certainty {other}"),
            });
        let result = classify_scoped_thermal_outcome(ScopedThermalOutcome {
            status,
            certainty,
            write_attempted: input["writeAttempted"].as_bool().unwrap(),
            has_readback: !input["readback"].is_null(),
            readback_matched: input["readbackMatched"].as_bool().unwrap(),
            confirmation_unavailable: input["confirmationUnavailable"].as_bool().unwrap(),
        });
        assert_eq!(
            expected["progress"],
            format!("{:?}", result.progress),
            "{id}"
        );
        assert_eq!(expected["stage"], format!("{:?}", result.stage), "{id}");
        assert_eq!(
            expected["disposition"],
            format!("{:?}", result.disposition),
            "{id}"
        );
        assert_eq!(
            expected["certainty"].as_str(),
            result
                .certainty
                .map(|certainty| format!("{certainty:?}"))
                .as_deref(),
            "{id}"
        );
    }
}
