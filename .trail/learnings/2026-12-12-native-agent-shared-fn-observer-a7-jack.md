---
title: Native Agent shared Fn observer (A7)
author: Jack
date: 2026-12-12
branch: feat/native-agent-function-row-fn
---

## Decided
- One Fn observer (session_native/function_key.rs) for the function row and the special keys: one more subscriber of the shared reactive_input sink, run while either role wants it (a watch bitmask of readers). Both read one AtomicU8 tri-state; the function row also gets every change through a listener into Admission::observe_fn.
- It ports managed FunctionKeyObservation, not the special-key two-state Fn: start released, short 0x04 report or failed packet = unknown, device/session change = released, empty or other report id = no change. Decoder is openblade_domain::special_keys::fn_report.
- A status whose Driver mode is not Active assumes Fn released (managed SetDriverModeConfirmed(false)/SetDriverModeUnknown); reconnect, failure and stop do not (resetInput: false).
- Function row admits RZ09-0581 and RZ09-0528 (managed SupportsDevice). RZ09-0484 stays refused: its hook path is Blade18DefaultFnInputState, not ported.
- Managed vectors: FunctionKeyObservationNativeVectorTests -> tests/data/function-key-vectors.json, replayed by function_key::tests::vectors.
## Watch out
- Lock order: FunctionKey inner lock, then Admission state lock. Admission calls the observer (select, observe) only after dropping its own lock.
- CI test filters are module paths: a new session_native module needs its own filter rows in rust.yml or its tests never run.
- No exclusivity against a managed Agent's hook; no-op effects now swallow keys when Fn, Driver mode and primary mode are known (only with a managed Service today).
