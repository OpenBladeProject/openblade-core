//! Exact0581 linked state/target codec. No transport authority.
use crate::RazerReport;
use openblade_types::ProtocolValidationFailure as Failure;
#[derive(Clone, Debug)]
pub struct FanPair {
    commands: [RazerReport; 2],
}
impl FanPair {
    /// The reviewed `0D/02` `[1, channel, selector, manual]` pair under the
    /// Balanced (0), Performance (2), Battery Saver (3), Silent (5) or Battery
    /// Balanced (6) selector. The recipe decides which of them a baseline and
    /// power source admit (`fan_recipe::Plan::select`).
    pub fn state(ids: [u8; 2], selector: u8, manual: bool) -> Option<Self> {
        if !matches!(selector, 0 | 2 | 3 | 5 | 6) {
            return None;
        }
        Self::new(ids, 2, |i| ([1, i + 1, selector, u8::from(manual)], 4))
    }
    /// Equal targets on both channels (Fixed, Maximum and every recipe entry).
    pub fn target(ids: [u8; 2], rpm: u16) -> Option<Self> {
        Self::targets(ids, [rpm, rpm])
    }
    /// One target per channel, channel 1 first (the CPU fan, then the GPU fan),
    /// as the managed curve writes them: the same reviewed `0D/01`
    /// `[1, channel, rpm / 100]` command, one value per report.
    pub fn targets(ids: [u8; 2], rpm: [u16; 2]) -> Option<Self> {
        if rpm
            .iter()
            .any(|r| !(2000..=5400).contains(r) || !r.is_multiple_of(100))
        {
            return None;
        }
        Self::new(ids, 1, |i| {
            ([1, i + 1, (rpm[i as usize] / 100) as u8, 0], 3)
        })
    }
    fn new(ids: [u8; 2], command: u8, payload: impl Fn(u8) -> ([u8; 4], usize)) -> Option<Self> {
        if ids.contains(&0) || ids[0] == ids[1] {
            return None;
        }
        Some(Self {
            commands: core::array::from_fn(|i| {
                let (p, n) = payload(i as u8);
                RazerReport::create(ids[i], 13, command, &p[..n])
                    .expect("reviewed bounded fan pair")
            }),
        })
    }
    pub fn commands(&self) -> &[RazerReport; 2] {
        &self.commands
    }
    pub fn acknowledge(&self, index: usize, reply: &[u8]) -> Result<(), Failure> {
        let c = self.commands.get(index).ok_or(Failure::PayloadValidator)?;
        let b = c.encode();
        let n = b[5] as usize;
        if c.validate_response(reply, Some(n as i32))?.as_slice() != &b[8..8 + n] {
            return Err(Failure::PayloadValidator);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_fan_pairs_validate_envelope_and_each_channel() {
        for pair in [
            FanPair::state([3, 4], 2, true).unwrap(),
            FanPair::state([5, 6], 0, false).unwrap(),
            FanPair::target([7, 8], 3700).unwrap(),
        ] {
            for i in 0..2 {
                let mut b = pair.commands()[i].encode();
                b[0] = 2;
                assert!(pair.acknowledge(i, &b).is_ok());
                assert!(pair.acknowledge(1 - i, &b).is_err());
                b[88] ^= 1;
                assert!(pair.acknowledge(i, &b).is_err());
            }
        }
        assert!(FanPair::target([1, 2], 3701).is_none());
        assert!(FanPair::state([1, 1], 0, true).is_none());
    }
    #[test]
    fn only_the_reviewed_selectors_have_a_state_pair() {
        for selector in 0..=u8::MAX {
            for manual in [false, true] {
                let pair = FanPair::state([3, 4], selector, manual);
                assert_eq!(
                    pair.is_some(),
                    matches!(selector, 0 | 2 | 3 | 5 | 6),
                    "{selector}"
                );
                let Some(pair) = pair else { continue };
                for (i, command) in pair.commands().iter().enumerate() {
                    assert_eq!(
                        &command.encode()[5..12],
                        &[4, 13, 2, 1, i as u8 + 1, selector, u8::from(manual)]
                    );
                }
            }
        }
    }
    #[test]
    fn each_channel_carries_its_own_target_and_either_bound_refuses() {
        let pair = FanPair::targets([7, 8], [2300, 5400]).unwrap();
        let [a, b] = pair.commands().clone().map(|c| c.encode());
        assert_eq!(&a[5..11], &[3, 13, 1, 1, 1, 23]);
        assert_eq!(&b[5..11], &[3, 13, 1, 1, 2, 54]);
        for i in 0..2 {
            let mut r = pair.commands()[i].encode();
            r[0] = 2;
            assert!(pair.acknowledge(i, &r).is_ok());
            assert!(pair.acknowledge(1 - i, &r).is_err());
        }
        let equal = FanPair::targets([7, 8], [3700, 3700])
            .unwrap()
            .commands()
            .clone();
        assert_eq!(
            equal.map(|c| c.encode()),
            FanPair::target([7, 8], 3700)
                .unwrap()
                .commands()
                .clone()
                .map(|c| c.encode())
        );
        for bad in [
            [1900, 3000],
            [3000, 1900],
            [5500, 3000],
            [3000, 5500],
            [3050, 3000],
            [3000, 3050],
        ] {
            assert!(FanPair::targets([7, 8], bad).is_none(), "{bad:?}");
        }
        assert!(FanPair::targets([7, 7], [3000, 3000]).is_none());
    }
}
