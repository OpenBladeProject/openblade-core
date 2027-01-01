//! Actual fan actuation on the existing serialized Reader, including retained Stop IDs.
use super::mutation::{EXCHANGES_BEFORE_CHECK, Pace, Permit, Refusal, Setters};
use super::*;
use openblade_domain::{
    fan_history::{CONTRACT, CURVE_CONTRACT},
    fan_recipe::{FanIntent, Plan, automatic_handback, return_stage_holds},
};
use openblade_protocol::fan::FanPair;
impl<P: Port> Reader<P, ReadAdmission> {
    pub(super) async fn apply_fan(
        &mut self,
        permit: &dyn Permit,
        limit: Limit<'_>,
    ) -> Option<ObservedPerformance> {
        let admission = self.admission;
        let fence = super::mutation::PowerFence::new(permit);
        let mut authorize = || fence.authorize();
        let cleanup = permit.cleanup();
        let mut pace = Pace::start(self);
        let (baseline, power, preflight) = if cleanup {
            let r = permit.fan_record()?;
            let mut a = Attempt {
                reader: self,
                completed: false,
            };
            let b = a
                .read_reserved_pair(&mut authorize, admission, limit, r.cleanup[0], false)
                .await?;
            // Automatic fans in this fresh, agreeing 0D/82 pair are firmware's
            // own handback state, under any selector and power source; neither
            // is the owned manual-fan obligation, so 07/8C is not read for it.
            // Managed writes nothing then (`OwnedManualFanHandbackBlockReason`:
            // "already uses firmware-managed Automatic mode") and
            // `ObserveTopology` clears ownership, so settle with 51 before any
            // plan exists: recipe-less selectors never reach a setter.
            // A disagreeing or undecodable readback has no baseline. Stop
            // publishes nothing and reads no Custom levels: Custom with Automatic
            // fans settles whatever its levels (managed reads them and settles
            // too; see docs/windows-rust-native-fans.md).
            if automatic_handback(b) {
                a.completed = true;
                permit.record_fan(51).ok()?;
                return Some(b);
            }
            let p = a
                .read_power(r.cleanup[1][0], &mut authorize, admission, limit)
                .await?;
            a.completed = true;
            (b, p, r.preflight)
        } else {
            // The record names these preflight IDs, so they are pinned with
            // the recipe's.
            let modes = self.reserve_retained_pair()?;
            let power = self.reserve_retained_pair()?;
            let mut a = Attempt {
                reader: self,
                completed: false,
            };
            // An explicit reply publishes this baseline, so it uses the same
            // Custom getter admission as every other native observation: a
            // Custom selector is reported with its read levels, or with none
            // for a pair this model does not offer.
            let b = a
                .read_reserved_pair(&mut authorize, admission, limit, modes, true)
                .await?;
            let p = a
                .read_power(power[0], &mut authorize, admission, limit)
                .await?;
            a.completed = true;
            (b, p, [modes, power])
        };
        let source = fence.admit(power)?;
        let (plan, ids, rereads, budget) = if cleanup {
            // A battery reading Windows does not confirm hands nothing back
            // and keeps the owner's evidence.
            if !fence.admits_fan_source(source) {
                permit.refused(Refusal::PowerChanged);
                return None;
            }
            let r = permit.fan_record()?;
            // Fresh generic-manual topology retains only this already established
            // owner, under the plan of the class its record was admitted on:
            // the check compares the selector and the manual flag, which no
            // class changes. The class now may differ from the recorded one:
            // the handback commands are the same on every external class,
            // managed owned Stop admits any fresh external reading that agrees
            // with Windows AC, and the handback's own plan below is selected
            // for the class read now. The rows keep the recorded source.
            let owned = Plan::owned(baseline, r.intent, r.targets, r.source)?;
            if !owned.confirms(baseline) || owned.selector != r.selector {
                return None;
            }
            // A thermal submission still unresolved fences the handback too
            // (managed `ScopedThermalWriteBlockReason`, prior-authority cleanup
            // included).
            if permit.thermal_fenced(limit.deadline.saturating_duration_since(Instant::now())) {
                permit.refused(Refusal::ThermalPending);
                return None;
            }
            let plan = Plan::select(baseline, FanIntent::checked(0, 3700)?, source)?;
            let rereads = self.reserve_rereads(&plan)?;
            (plan, r.cleanup[2..].to_vec(), rereads, None)
        } else {
            // Owned Stop cleanup above keeps the owner's selector: shutdown hands
            // back to firmware without applying saved settings. An explicit
            // return to Automatic writes the saved destination's own setters.
            let (intent, performance) = permit.resolve_fan(source, baseline).ok()??;
            // ManualCurve enters at maximum, as managed's explicit request and
            // its restart recovery do; the curve loop's steps carry their
            // per-channel targets and never enter manual mode.
            let plan = if intent.curve() {
                Plan::curve(baseline, permit.curve_step(), source)
            } else {
                Plan::select_toward(baseline, intent, source, performance)
            };
            // Automatic requested and already reported: a true no-op when the
            // plan is unchanged or no native plan exists (Automatic fans under
            // Custom, or under a battery selector on unclassified power).
            // Nothing is written; the reply names any saved destination left
            // unapplied. A plan that changes the destination applies it.
            // The permit refuses HyperBoost here (managed read parity).
            if !intent.manual() && automatic_handback(baseline) && plan.is_none_or(|p| p.unchanged)
            {
                permit.confirm_fan_noop(source, baseline).ok()?;
                return Some(baseline);
            } // No ownership, no journal or setter.
            let Some(plan) = plan else {
                permit.refused(Refusal::NoFanRecipe(Plan::refusal(
                    baseline, intent, source,
                )));
                return None;
            };
            if !fence.admits_fan_source(source) {
                permit.refused(Refusal::PowerChanged);
                return None;
            }
            if permit.thermal_fenced(limit.deadline.saturating_duration_since(Instant::now())) {
                permit.refused(Refusal::ThermalPending);
                return None;
            }
            // A carried destination is applied through managed
            // `SetPerformanceAsync` or `SetCustomPerformanceAsync`, which
            // refuse Windows battery before any ordinary command
            // (`allowBattery: IsBatterySelectorCommand`) but admit a battery
            // preset's selectors there. A destination its class rule refuses
            // prepares nothing.
            if let Some(destination) = plan.destination
                && !fence.carry(destination, source)
            {
                permit.refused(Refusal::PowerChanged);
                return None;
            }
            let mut reserve = || self.reserve_retained_pair();
            let mut ids = Vec::new();
            for _ in 0..plan.pairs() {
                ids.push(reserve()?);
            }
            let mut cleanup_ids = Vec::new();
            if intent.manual() {
                for _ in 0..5 {
                    cleanup_ids.push(reserve()?);
                }
            }
            let rereads = self.reserve_rereads(&plan)?;
            let (remaining, fixed) = pace_of(&plan);
            // Request bytes are supplied by the retained permit, never client recipe bytes.
            let mut record = permit.fan_record()?;
            // A curve record is v4's alone, with its per-channel targets.
            record.contract = if plan.intent.curve() {
                CURVE_CONTRACT
            } else if cfg!(feature = "service-battery-policy-v1") {
                CONTRACT
            } else {
                openblade_domain::fan_history::PREVIOUS_CONTRACT
            }
            .into();
            record.intent = intent;
            record.selector = plan.selector;
            record.entry = plan.entry;
            record.source = source;
            record.preflight = preflight;
            record.ids = ids.clone();
            record.cleanup = cleanup_ids;
            record.custom = plan
                .custom_levels()
                .map(|levels| [levels.cpu as u8, levels.gpu as u8]);
            record.targets = plan.targets;
            record.validate().ok()?;
            permit.prepare_fan(record.clone()).ok()?;
            (plan, ids, rereads, Some((remaining, fixed)))
        };
        // Managed keeps an observed AC or battery selector only in the class
        // it first read (`ProductionBatteryPort` acPreset and
        // batterySelectorState with `EnsureThermalWritePowerAsync`), so such a
        // transition, owned Stop included, stops on a class change
        // (`Plan::pins_class`). Balanced has no such pin. The class is this
        // operation's own first reading, not the recorded one, so a steady
        // Stop on another class still completes.
        if plan.pins_class() {
            fence.pin_class();
        }
        let mut a = Attempt {
            reader: self,
            completed: false,
        };
        // Owned cleanup is paced once, before its 31: a handback that cannot
        // finish by its deadline ends with no row and no setter, so it leaves
        // nothing unsettled. Its baseline reads may already have used the
        // owner's reserved IDs, so the owner's one attempt stays spent.
        if cleanup {
            let (remaining, fixed) = pace_of(&plan);
            if !Pace::covers_before_rows(
                a.reader,
                permit.append_pace(),
                remaining,
                plan.setters() as u32,
                fixed,
                limit,
            ) {
                a.completed = true;
                return None;
            }
        }
        a.checkpoint(&mut authorize, admission, limit).ok()?;
        pace.prepared(a.reader, || permit.record_fan(if cleanup { 31 } else { 0 }))
            .ok()?;
        // The setters take the first reserved IDs in order; the power readings,
        // any intermediate read and the final reads follow.
        let mut next = ids.iter().copied();
        let mut groups = Vec::new();
        if let Some(destination) = plan.destination {
            // The saved destination's own setters, with the performance
            // writer's codec and bytes: no fan pair first.
            groups.push(Group::Destination(Setters::new(destination, &mut || {
                next.next()
            })?));
        } else {
            if plan.entry {
                groups.push(Group::Fan(FanPair::state(
                    next.next()?,
                    plan.selector,
                    true,
                )?));
            }
            groups.push(Group::Fan(if plan.intent.manual() {
                FanPair::targets(next.next()?, plan.target_pair())?
            } else {
                FanPair::state(next.next()?, plan.selector, false)?
            }));
        }
        let setters = plan.setters();
        let power_start = ids.len() - next.len();
        let mut step = 0usize;
        let mut last_state = None;
        let mut last_target = None;
        for (group_index, group) in groups.iter().enumerate() {
            // An entry's target pair, and the readback before it, wait after its
            // state pair as managed does: read earlier, the pair could still be
            // the value just written rather than the one firmware kept.
            if group_index == 1
                && let Some(at) = last_state
            {
                sleep_until(limit.deadline.min(at + Duration::from_millis(210))).await;
                limit.check().ok()?;
            }
            if group_index == 1 && plan.intermediate {
                let observed = a
                    .read_reserved_pair(&mut authorize, admission, limit, ids[ids.len() - 2], false)
                    .await?;
                if !plan.confirms(observed) {
                    return None;
                }
            }
            for (index, command) in group.commands().into_iter().enumerate() {
                if let Some(at) = last_target {
                    sleep_until(limit.deadline.min(at + Duration::from_millis(65))).await;
                    limit.check().ok()?;
                }
                // Managed brackets each fan command's query with Windows
                // samples too (`AdmitOrdinaryThermalCommandAsync`).
                let Some(windows) = fence.before_query() else {
                    permit.refused(Refusal::PowerChanged);
                    return None;
                };
                let current = a
                    .read_power(
                        ids[power_start + step / 2][step % 2],
                        &mut authorize,
                        admission,
                        limit,
                    )
                    .await?;
                // The commands are the same on every external class; a class
                // change continues only while the permit's destination holds.
                if !fence.admits(current, source, windows) {
                    permit.refused(Refusal::PowerChanged);
                    return None;
                }
                // Paced once, before the first intent row (`mutation::Pace`);
                // owned Stop cleanup is not paced. A refusal here submitted
                // nothing: retirement records it as known not submitted (row
                // 6) and returns the record's IDs to the pool.
                if step == 0
                    && let Some((remaining, fixed)) = budget
                    && !pace.covers(
                        a.reader,
                        remaining - EXCHANGES_BEFORE_CHECK,
                        setters as u32,
                        fixed,
                        limit,
                    )
                {
                    a.completed = true;
                    permit.refused(Refusal::Deadline);
                    return None;
                }
                // Managed rereads the stage after the adapter and right before
                // the setter, so a selector another program chose meanwhile is
                // not written back. Before the first setter nothing was sent;
                // after it the row stays unsettled, as for every stop there.
                if let Some(&transactions) = rereads.get(step) {
                    let channels = a
                        .read_channels(&mut authorize, admission, limit, transactions)
                        .await;
                    // Not `read_reserved`'s, so an unanswered one is reported
                    // here.
                    if channels.is_none() {
                        a.reader
                            .thermal_read_ended(false, &mut authorize, admission, limit);
                    }
                    let channels = channels?;
                    if !return_stage_holds(plan.selector, step, channels) {
                        if step == 0 {
                            a.completed = true;
                            permit.refused(Refusal::SelectorChanged);
                        }
                        return None;
                    }
                }
                // From here a setter may reach the device, and a later Reader
                // or the journal's cross-family checks may rely on the
                // record's IDs, so they stay pinned until the record settles
                // (`FanPermit::settle_pins`). Owned Stop cleanup reserved none
                // of its own.
                a.reader.retain(permit);
                a.checkpoint(&mut authorize, admission, limit).ok()?;
                permit
                    .record_fan(if cleanup { 40 } else { 10 } + step as u8 * 2)
                    .ok()?;
                a.checkpoint(&mut authorize, admission, limit).ok()?;
                let mut frame = [0; FRAME_LENGTH];
                frame[1..].copy_from_slice(&command.encode());
                a.transfer(Transfer::SendMutation(frame), limit)
                    .await
                    .ok()?;
                if plan.intent.manual() && (!plan.entry || group_index == 1) {
                    last_target = Some(Instant::now());
                } else {
                    last_state = Some(Instant::now());
                }
                limit.wait(SETTLE).await.ok()?;
                a.checkpoint(&mut authorize, admission, limit).ok()?;
                let (length, reply) = a.transfer(Transfer::ReceiveReply, limit).await.ok()?;
                report_id_zero_reply(length, &reply)?;
                group.acknowledge(index, &reply[1..])?;
                permit
                    .record_fan(if cleanup { 41 } else { 11 } + step as u8 * 2)
                    .ok()?;
                step += 1;
            }
        }
        if step != setters {
            return None;
        }
        // Custom settles only with its levels read back, as the performance
        // writer's final read does.
        let observed = match plan.custom_levels() {
            Some(_) => {
                let final_ids = *ids.get(ids.len().checked_sub(2)?)?;
                a.read_reserved_custom(&mut authorize, admission, limit, final_ids, *ids.last()?)
                    .await?
            }
            None => {
                a.read_reserved_pair(&mut authorize, admission, limit, *ids.last()?, false)
                    .await?
            }
        };
        if !plan.confirms(observed) {
            return None;
        }
        a.checkpoint(&mut authorize, admission, limit).ok()?;
        permit
            .record_fan(if plan.intent.manual() { 30 } else { 50 })
            .ok()?;
        a.completed = true;
        Some(observed)
    }
    /// Two getters before each setter of a return that rereads its stage,
    /// none for any other plan. Reserved whole before any row, so a pool too
    /// small for them writes nothing. The record does not name them, as it
    /// names no other read-only observation (`transaction_seed`).
    fn reserve_rereads(&mut self, plan: &Plan) -> Option<Vec<[u8; 2]>> {
        let pairs = if plan.rereads() { plan.setters() } else { 0 };
        (0..pairs).map(|_| self.reserve_pair()).collect()
    }
}
/// The exchanges a fan plan has left before its first setter, and its
/// scheduled spacing. Each setter is one power read and its own exchange; the
/// intermediate pair, the final pair and any Custom levels follow, and a
/// return that rereads its stage has a pair before each setter. An entry waits
/// up to 210 ms after its state pair, before the intermediate pair, and a
/// manual target pair 65 ms between its commands.
fn pace_of(plan: &Plan) -> (u32, Duration) {
    let remaining = 2 * plan.setters() as u32
        + 2 * u32::from(plan.intermediate)
        + 2
        + 2 * u32::from(plan.custom_levels().is_some())
        + if plan.rereads() {
            2 * plan.setters() as u32
        } else {
            0
        };
    let fixed = Duration::from_millis(
        if plan.entry { 210 } else { 0 } + if plan.intent.manual() { 65 } else { 0 },
    );
    (remaining, fixed)
}
/// One run of setters: a fan state or target pair, or a carried destination's
/// own setters.
enum Group {
    Fan(FanPair),
    Destination(Setters),
}
impl Group {
    fn commands(&self) -> Vec<&RazerReport> {
        match self {
            Self::Fan(pair) => pair.commands().iter().collect(),
            Self::Destination(setters) => setters.commands().collect(),
        }
    }
    fn acknowledge(&self, index: usize, reply: &[u8]) -> Option<()> {
        match self {
            Self::Fan(pair) => pair.acknowledge(index, reply).ok(),
            Self::Destination(setters) => setters.acknowledge(index, reply),
        }
    }
}
