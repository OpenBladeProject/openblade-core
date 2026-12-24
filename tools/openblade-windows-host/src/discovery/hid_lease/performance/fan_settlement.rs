//! The read-only look at the fans after a fan recipe stopped between its
//! setters (`mutation::Permit::settles_fans`). It sends only getters the
//! thermal recipes already send: 0D/82 for both fans, and 0D/87 where they
//! report Custom. It reads no 07/8C, so the charger's class does not matter,
//! and it sends no setter: the permit judges what it read.
use super::*;

/// The gap between the two looks: the pause a fan state setter gets before
/// the next command (`fan.rs`), so a flag firmware is still changing shows as
/// two different readings.
const APART: Duration = Duration::from_millis(210);

impl<P: Port> Reader<P, ReadAdmission> {
    /// Reads both fans twice and hands the permit what they reported, where
    /// both looks agree. A changed admission, a failed read or two different
    /// looks hand it nothing, and nothing is concluded.
    pub(super) async fn settle_fans(
        &mut self,
        permit: &dyn mutation::Permit,
        limit: Limit<'_>,
    ) -> Option<()> {
        if self.poisoned {
            return None;
        }
        let mut authorize = || permit.authorize();
        let admission = self.admission;
        // Bounded as every observation's pair read is (`observe`).
        let limit = Limit {
            deadline: limit.deadline.min(Instant::now() + MAX_OBSERVATION),
            ..limit
        };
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
        if first != second {
            attempt.completed = true;
            return None;
        }
        // Custom is a complete preset only with its levels.
        if let [(4, 0 | 1), other] = second
            && other == second[0]
        {
            let [cpu, gpu] = attempt.reader.reserve_pair()?;
            for (id, component) in [
                (cpu, CustomPerformanceComponent::Cpu),
                (gpu, CustomPerformanceComponent::Gpu),
            ] {
                let query = CustomPerformanceQuery::new(id, component);
                attempt
                    .read_custom(query, &mut authorize, admission, limit)
                    .await?;
            }
        }
        // The check that the row is written under: nothing comes between them.
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        attempt.completed = true;
        permit
            .fans_read(second.map(|(selector, manual)| [selector, manual]))
            .ok()
    }
}
