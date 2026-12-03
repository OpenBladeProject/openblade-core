//! The journal capacity an owned Auto needs, kept back from every other
//! journaled operation.
//!
//! The journal is bounded (`journal::MAXIMUM_RECORDS` and
//! `MAXIMUM_FILE_BYTES`) and a full one refuses Auto's records, so an
//! owned Stop could otherwise spend the capacity its own handback needs.
//! Managed has no caller-driven duty read and runs `VerifyOwnedStop` only a
//! few times (`So6120OwnedStopSession.cs` 93-115), so it never meets this
//! bound. Here every verification read is admitted only when Auto's
//! complete record sequence still fits after it.
//!
//! Records are counted from the restore's shape
//! (`duty::DutyOperation::restore_calls`) and the session's one record per
//! ledger call. Bytes are priced from the largest snapshot, write and record
//! this journal has already appended, since Auto repeats entry's operations
//! over the same mailbox and contract. A transfer's result record grows with
//! the polls the EC needs (up to the options' poll bound), so a later one
//! can outgrow every earlier one: the byte price carries [`BYTE_MARGIN`].

use openblade_domain::fan_stop::duty::RestoreCalls;
use openblade_domain::fan_stop::journal;
use openblade_domain::fan_stop::mailbox::published_commands;

/// The factor on every priced byte: a later transfer that needs up to as
/// many polls again as the most this journal has seen still fits.
const BYTE_MARGIN: usize = 2;
/// Auto's durable completion (`Entry::Complete`), which the owner appends
/// after the restore.
const COMPLETION_RECORDS: usize = 1;
/// A failed Auto's fence record (`Entry::Fence`).
const FENCE_RECORDS: usize = 1;

/// The records one ledgered transfer appends when it completes: its start,
/// a prepared request and a publication per published command, and its
/// result.
const fn transfer_records(write: bool) -> usize {
    2 + 2 * published_commands(write)
}

/// The largest costs this journal has appended, in bytes.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Costs {
    /// One complete snapshot: its transfers and its observation record.
    snapshot: usize,
    /// One write's transfer records.
    write: usize,
    /// Any one record.
    record: usize,
}

impl Costs {
    pub(super) fn snapshot(&mut self, bytes: usize) {
        self.snapshot = self.snapshot.max(bytes);
    }

    pub(super) fn write(&mut self, bytes: usize) {
        self.write = self.write.max(bytes);
    }

    pub(super) fn record(&mut self, bytes: usize) {
        self.record = self.record.max(bytes);
    }
}

/// A journal cost: records and bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Price {
    pub(super) records: usize,
    pub(super) bytes: usize,
}

/// One verification snapshot of `snapshot_commands` reads and its
/// observation record.
pub(super) fn snapshot(costs: &Costs, snapshot_commands: usize) -> Price {
    Price {
        records: snapshot_commands * transfer_records(false) + 1,
        bytes: BYTE_MARGIN * costs.snapshot,
    }
}

/// The most one owned Auto appends: the restore's calls, its completion,
/// and the fence a failed Auto records.
pub(super) fn auto(costs: &Costs, calls: RestoreCalls, snapshot_commands: usize) -> Price {
    let singles =
        calls.claims + calls.intents + calls.checkpoints + COMPLETION_RECORDS + FENCE_RECORDS;
    Price {
        records: calls.observations * snapshot(costs, snapshot_commands).records
            + calls.submissions * transfer_records(true)
            + singles,
        bytes: BYTE_MARGIN
            * (calls.observations * costs.snapshot
                + calls.submissions * costs.write
                + singles * costs.record),
    }
}

/// Whether `price` and then `reserve` still fit a journal of `records`
/// records and `bytes` bytes.
pub(super) fn admits(records: i64, bytes: usize, price: Price, reserve: Price) -> bool {
    let records = usize::try_from(records).unwrap_or(usize::MAX);
    let maximum_records = usize::try_from(journal::MAXIMUM_RECORDS).unwrap_or(0);
    records
        .checked_add(price.records)
        .and_then(|records| records.checked_add(reserve.records))
        .is_some_and(|records| records <= maximum_records)
        && bytes
            .checked_add(price.bytes)
            .and_then(|bytes| bytes.checked_add(reserve.bytes))
            .is_some_and(|bytes| bytes <= journal::MAXIMUM_FILE_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn price(records: usize, bytes: usize) -> Price {
        Price { records, bytes }
    }

    #[test]
    fn the_reserve_admits_exactly_up_to_the_journal_bounds() {
        let maximum = usize::try_from(journal::MAXIMUM_RECORDS).unwrap();
        let bytes = journal::MAXIMUM_FILE_BYTES;
        // Records: exactly at the bound fits, one more does not.
        assert!(admits(100, 0, price(10, 0), price(maximum - 110, 0)));
        assert!(!admits(100, 0, price(10, 0), price(maximum - 109, 0)));
        // Bytes: exactly at the bound fits, one more does not.
        assert!(admits(0, 1_000, price(0, 24), price(0, bytes - 1_024)));
        assert!(!admits(0, 1_000, price(0, 24), price(0, bytes - 1_023)));
        // Overflow never admits.
        assert!(!admits(0, 0, price(usize::MAX, 0), price(1, 0)));
        assert!(!admits(0, usize::MAX, price(0, 1), price(0, 0)));
    }

    #[test]
    fn auto_is_priced_from_the_restore_shape_and_the_largest_costs() {
        let mut costs = Costs::default();
        costs.snapshot(130);
        costs.snapshot(100);
        costs.write(20);
        costs.record(19);
        costs.record(7);
        let calls = RestoreCalls {
            claims: 1,
            observations: 15,
            intents: 4,
            submissions: 4,
            checkpoints: 4,
        };
        // Thirteen reads of four records, and the observation record.
        assert_eq!(snapshot(&costs, 13), price(53, 260));
        // One claim, fifteen snapshots, four writes of six records, four
        // intents, four checkpoints, the completion and a fence.
        assert_eq!(
            auto(&costs, calls, 13),
            price(
                1 + 15 * 53 + 4 * 6 + 4 + 4 + 1 + 1,
                2 * (15 * 130 + 4 * 20 + 11 * 19)
            )
        );
    }
}
