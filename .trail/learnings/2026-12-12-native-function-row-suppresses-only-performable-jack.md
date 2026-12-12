---
title: Native function row suppresses only performable actions
author: Jack
date: 2026-12-12
branch: feat/native-agent-function-row-fn
touches:
  - docs/windows-native-agent-function-row.md
  - docs/windows-native-agent-special-keys.md
  - rust/crates/openblade-domain/src/function_row.rs
  - rust/crates/openblade-domain/tests/function_row_policy.rs
  - rust/crates/openblade-domain/tests/function_row_vectors.rs
  - rust/crates/openblade-platform-windows/src/function_row_hook.rs
  - rust/crates/openblade-platform-windows/src/function_row_hook/native.rs
  - rust/crates/openblade-platform-windows/src/function_row_hook/tests.rs
  - tools/openblade-windows-host/src/session_native/display_query/brightness_port.rs
  - tools/openblade-windows-host/src/session_native/function_key.rs
---

## Decided
- The native function-row hook suppresses a new press only when the build can perform its action now. `Observation::performable` (a 12-bit `Actions` set packed into the hook's admission word) gates both the Windows-hook and Razer-driver policies, and `effects::performable` in the host is the single registry: nothing without the brightness write, and the two display brightness keys only while the Display endpoint publishes its `BrightnessPort` route (`BrightnessPort::watch` tells the admission).
- A new effect registers its actions in `effects::performable`; do not re-inject a key after an `Unsupported` effect.
- This corrects the earlier learning (2026-12-12 shared Fn observer): every Driver-mode source, not "only a managed Service today", could make media, keyboard brightness and Project presses suppressible, and each would have been swallowed.
- Native gives the Windows hook `FunctionKeyObservation`'s stricter rules on purpose. Managed's Windows hook reads `performanceFunctionKeyPressed`, which is two-state and never reset; `FunctionKeyObservation` is the Razer-driver backend's observer.

## Tried and ruled out
- Counting `Unsupported` as delivered and relying on Fn staying unknown: once Fn is observed, every admitted key with a no-op effect is lost.

## Watch out
- The admission word's expiry now has 44 bits of microseconds (about 203 days) and saturates to unknown after that.
- A double action between a managed and a native hook is not reachable: a hook acts only by suppressing, and the only native suppression needs the managed Display pipe. An explicit cross-Agent claim is still a packaging prerequisite.
