//! Managed `Blade18DefaultFnInputState` and the helpers of
//! `WindowsReactiveKeyboardSource` that gate it: the low-level hook's latch
//! for every key the layer maps.
//!
//! A consumed (swallowed) press stays latched until its release: Windows never
//! sets the async key-down bit for a key a low-level hook swallowed, so its
//! own repeats look like fresh downs. A passed press stays passed until its
//! release or a fresh physical down. Every decision is made from state the
//! caller already holds; the only question asked during an edge is the fresh
//! exclusive-keyboard check, and only for an edge that could be swallowed.
//! The table is fixed, one slot per mapped key, so nothing allocates.

use super::{ACTION_COUNT, Action, Key, allows_function_row, is_function_row_scan};
use crate::function_row::Phase;

/// Managed `Blade18DefaultFnInputEvent`: an action edge of one key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event {
    pub key: Key,
    pub action: Action,
    pub phase: Phase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Press {
    consume: bool,
    canceled: bool,
    fresh_pass_through: bool,
}

/// What the hook does with one edge.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Decision {
    /// Swallow the edge.
    pub suppress: bool,
    /// The action edge it confirms, when it is swallowed.
    pub event: Option<Event>,
    /// The fresh topology check refused: every latch now passes, and the
    /// caller cancels the actions it queued (managed `cancelForTopology`).
    pub topology_lost: bool,
}

/// What a Raw Input edge the hook did not see changed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Reconciled {
    /// The edge was a key this state tracks or owns.
    pub reconciled: bool,
    /// The release of a consumed press that the hook never saw.
    pub release: Option<Event>,
    /// The hook may have been removed: ask for a fresh one.
    pub reinstall: bool,
}

/// Managed `Blade18DefaultFnInputState`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Keyboard {
    presses: [Option<Press>; ACTION_COUNT],
}

fn slot(key: Key) -> Option<(usize, Action)> {
    key.action().map(|action| (action.index(), action))
}

impl Keyboard {
    fn press(&self, key: Key) -> Option<Press> {
        slot(key).and_then(|(index, _)| self.presses[index])
    }

    /// Managed `HasActiveFunctionRowKeys`: an F-row press in progress.
    #[must_use]
    pub fn has_active_function_row_keys(&self) -> bool {
        KEYS.iter()
            .zip(&self.presses)
            .any(|(key, press)| press.is_some() && is_function_row_scan(key.scan_code))
    }

    /// How many swallowed presses still owe a release: the hook keeps a
    /// delivery slot free for each.
    #[must_use]
    pub fn consumed_keys(&self) -> usize {
        self.presses
            .iter()
            .flatten()
            .filter(|press| press.consume)
            .count()
    }

    /// A swallowed press whose release is still owed.
    #[must_use]
    pub fn has_consumed_keys(&self) -> bool {
        self.presses.iter().flatten().any(|press| press.consume)
    }

    /// Managed `Process`: one hook edge of an admitted, current decision.
    pub fn process(
        &mut self,
        key: Key,
        key_down: bool,
        was_down: bool,
        function_held: bool,
        admitted: bool,
    ) -> (bool, Option<Event>) {
        let Some((index, action)) = slot(key) else {
            return (false, None);
        };
        let entry = &mut self.presses[index];
        if !key_down {
            let Some(released) = entry.take() else {
                return (false, None);
            };
            let event = (released.consume && !released.canceled).then_some(Event {
                key,
                action,
                phase: Phase::Up,
            });
            return (released.consume, event);
        }
        if let Some(repeated) = *entry
            && (was_down || repeated.consume)
        {
            let event =
                (repeated.consume && !repeated.canceled && action.repeats()).then_some(Event {
                    key,
                    action,
                    phase: Phase::Repeat,
                });
            return (repeated.consume, event);
        }
        // A fresh physical down of a passed key proves its old latch is stale;
        // choose again from the current Fn and admission. When the first edge
        // seen is already held, its decision is unknown: latch pass-through so
        // Fn pressed later cannot act in the middle of that press.
        let consume = !was_down && function_held && admitted;
        // Only a press the hook saw with Fn held may act through pass-through.
        *entry = Some(Press {
            consume,
            canceled: false,
            fresh_pass_through: !consume && !was_down && function_held,
        });
        let event = consume.then_some(Event {
            key,
            action,
            phase: Phase::Down,
        });
        (consume, event)
    }

    /// Managed `MaySuppress`: whether this edge could be swallowed, so the
    /// fresh topology check must run first.
    #[must_use]
    pub fn may_suppress(
        &self,
        key: Key,
        key_down: bool,
        was_down: bool,
        function_held: bool,
        admitted: bool,
    ) -> bool {
        self.press(key).is_some_and(|press| press.consume)
            || (key_down && !was_down && function_held && admitted && key.action().is_some())
    }

    /// Managed `ProcessBlade18KeyboardInput`: check a fresh exclusive
    /// keyboard before swallowing any edge, including repeats and releases
    /// latched while the topology was valid. A refused check passes every
    /// latch through for the rest of its press.
    pub fn process_exclusive(
        &mut self,
        key: Key,
        key_down: bool,
        was_down: bool,
        function_held: bool,
        mut admitted: bool,
        exclusive: impl FnOnce() -> bool,
    ) -> Decision {
        let mut topology_lost = false;
        if self.may_suppress(key, key_down, was_down, function_held, admitted) && !exclusive() {
            self.pass_through_all_presses();
            topology_lost = true;
            admitted = false;
        }
        let (suppress, event) = self.process(key, key_down, was_down, function_held, admitted);
        Decision {
            suppress,
            event,
            topology_lost,
        }
    }

    /// Managed `TryTakeFreshPassThrough`: the hook's pass-through decision of
    /// a new press made with Fn held, once. Repeats and held keys never
    /// qualify.
    pub fn take_fresh_pass_through(&mut self, key: Key) -> Option<Action> {
        let (index, action) = slot(key)?;
        let press = self.presses[index].as_mut()?;
        if !press.fresh_pass_through {
            return None;
        }
        press.fresh_pass_through = false;
        (!press.consume).then_some(action)
    }

    /// Managed `PassThroughAllPresses`: a changed topology makes every hook
    /// latch ambiguous. The decisions stay, passing, so restoring the topology
    /// cannot activate held keys.
    pub fn pass_through_all_presses(&mut self) {
        for press in self.presses.iter_mut().flatten() {
            press.consume = false;
            press.canceled = true;
        }
    }

    /// Managed `Cancel`: consumed presses stay swallowed through their
    /// release, without their action.
    pub fn cancel(&mut self) {
        for press in self.presses.iter_mut().flatten() {
            if press.consume {
                press.canceled = true;
            }
        }
    }

    /// Managed `CancelPress`.
    pub fn cancel_press(&mut self, key: Key) {
        if let Some((index, _)) = slot(key)
            && let Some(press) = self.presses[index].as_mut()
            && press.consume
        {
            press.canceled = true;
        }
    }

    /// Managed `ReconcilePassedThroughEdge`: a Raw Input edge of the laptop
    /// keyboard that the hook did not see already reached its target. A down
    /// latches pass-through for the rest of that press; an up ends the press
    /// and owes the release of a consumed one. An untracked key counts only
    /// when `allow_untracked` says the hook owns it.
    pub fn reconcile(
        &mut self,
        key: Key,
        key_down: bool,
        allow_untracked: bool,
    ) -> (bool, Option<Event>) {
        let Some((index, action)) = slot(key) else {
            return (false, None);
        };
        let entry = &mut self.presses[index];
        if !allow_untracked && entry.is_none() {
            return (false, None);
        }
        if key_down {
            *entry = Some(Press {
                consume: false,
                canceled: false,
                fresh_pass_through: false,
            });
            return (true, None);
        }
        let release = entry
            .take()
            .filter(|released| released.consume && !released.canceled)
            .map(|_| Event {
                key,
                action,
                phase: Phase::Up,
            });
        (true, release)
    }

    /// Managed `ReconcileBlade18PassedThroughEdge`: a backend handoff can
    /// leave an existing Windows press to drain, so only keys the Windows hook
    /// owns start recovery and ask for a fresh hook.
    pub fn reconcile_missed_edge(
        &mut self,
        key: Key,
        key_down: bool,
        windows_hook_backend: bool,
    ) -> Reconciled {
        let owns = allows_function_row(key.scan_code, windows_hook_backend);
        let (reconciled, release) = self.reconcile(key, key_down, owns);
        Reconciled {
            reconciled,
            release,
            reinstall: reconciled && owns,
        }
    }
}

/// Every mapped key, in [`Action`] order.
const KEYS: [Key; ACTION_COUNT] = [
    Key::new(0x3B, false),
    Key::new(0x3C, false),
    Key::new(0x3D, false),
    Key::new(0x3E, false),
    Key::new(0x3F, false),
    Key::new(0x40, false),
    Key::new(0x41, false),
    Key::new(0x42, false),
    Key::new(0x43, false),
    Key::new(0x44, false),
    Key::new(0x57, false),
    Key::new(0x58, false),
    Key::new(0x48, true),
    Key::new(0x4B, true),
    Key::new(0x50, true),
    Key::new(0x4D, true),
    Key::new(0x53, true),
    Key::new(0x19, false),
    Key::new(0x13, false),
    Key::new(0x14, false),
];

const _: () = {
    let mut index = 0;
    while index < ACTION_COUNT {
        match KEYS[index].action() {
            Some(action) => assert!(action.index() == index),
            None => panic!("every key maps"),
        }
        index += 1;
    }
};
