//! The read-only look after a recipe stopped with its journal row open
//! (`mutation::Permit::settles`). It sends only getters the recipes already
//! send: 0D/82 for both fans, with 0D/87 where they report Custom, or 07/92
//! for the charge policy. It reads no 07/8C, so the charger's class does not
//! matter, and it sends no setter: the permit judges what it read.
use super::*;
use mutation::Settles;
use openblade_protocol::battery as codec;

/// The gap between the two looks: the pause a fan state setter gets before
/// the next command (`fan.rs`), so a flag firmware is still changing shows as
/// two different readings.
const APART: Duration = Duration::from_millis(210);

impl<P: Port> Reader<P, ReadAdmission> {
    /// Reads twice what `settles` names and hands the permit what it
    /// reported, where both looks agree. A changed admission, a failed read or
    /// two different looks hand it nothing, and nothing is concluded.
    pub(super) async fn settle(
        &mut self,
        permit: &dyn mutation::Permit,
        settles: Settles,
        limit: Limit<'_>,
    ) -> Option<()> {
        if self.poisoned {
            return None;
        }
        // Bounded as every observation's pair read is (`observe`).
        let limit = Limit {
            deadline: limit.deadline.min(Instant::now() + MAX_OBSERVATION),
            ..limit
        };
        match settles {
            Settles::Fans => self.settle_fans(permit, limit).await,
            Settles::Battery => self.settle_battery(permit, limit).await,
        }
    }

    /// The charge policy, which the setter's own confirmation reads the same
    /// way (`apply_battery`).
    async fn settle_battery(
        &mut self,
        permit: &dyn mutation::Permit,
        limit: Limit<'_>,
    ) -> Option<()> {
        let mut authorize = || permit.authorize();
        let admission = self.admission;
        let ids = self.reserve_pair()?;
        let mut attempt = Attempt {
            reader: self,
            completed: false,
        };
        let mut policies = [0; 2];
        for (index, id) in ids.into_iter().enumerate() {
            if index > 0 {
                let apart = Duration::from_millis(codec::CONFIRMATION_INTERVAL_MS);
                limit.wait(apart).await.ok()?;
            }
            let query = codec::policy_query(id);
            let reply = attempt
                .battery_exchange(&query, false, &mut authorize, admission, limit)
                .await?;
            policies[index] = codec::policy(&query, &reply[1..]).ok()?;
        }
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        attempt.completed = true;
        let [first, second] = policies;
        (first == second).then_some(())?;
        permit.looked([[first, 0], [second, 0]], None).ok()
    }

    async fn settle_fans(&mut self, permit: &dyn mutation::Permit, limit: Limit<'_>) -> Option<()> {
        let mut authorize = || permit.authorize();
        let admission = self.admission;
        let pairs = [self.reserve_pair()?, self.reserve_pair()?];
        let mut attempt = Attempt {
            reader: self,
            completed: false,
        };
        let first = attempt
            .read_channels(&mut authorize, admission, limit, pairs[0])
            .await?;
        limit.wait(APART).await.ok()?;
        let second = attempt
            .read_channels(&mut authorize, admission, limit, pairs[1])
            .await?;
        let state = |[(selector, flag), other]: [(u8, u8); 2]| {
            (other == (selector, flag))
                .then(|| thermal_state(selector, flag))
                .flatten()
        };
        if first != second {
            attempt.completed = true;
            for seen in [first, second].into_iter().filter_map(state) {
                permit.unconfirmed(seen);
            }
            return None;
        }
        let mut performance = state(second);
        // Custom is a complete preset only with its levels.
        if let Some(ObservedPerformance::Custom { levels, .. }) = &mut performance {
            let [cpu, gpu] = attempt.reader.reserve_pair()?;
            let mut read = Vec::with_capacity(2);
            for (id, component) in [
                (cpu, CustomPerformanceComponent::Cpu),
                (gpu, CustomPerformanceComponent::Gpu),
            ] {
                let query = CustomPerformanceQuery::new(id, component);
                read.push(
                    attempt
                        .read_custom(query, &mut authorize, admission, limit)
                        .await?,
                );
            }
            *levels = ReadCustomLevels::rz09_0581(read[0], read[1]);
        }
        // The check that the row is written under: nothing comes between them.
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        attempt.completed = true;
        let observed = second.map(|(selector, manual)| [selector, manual]);
        permit.looked(observed, performance).ok()
    }
}
