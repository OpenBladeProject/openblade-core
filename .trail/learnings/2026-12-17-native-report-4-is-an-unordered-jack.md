---
title: Native report 4 is an unordered key snapshot
author: Jack
date: 2026-12-17
branch: feat/rust-windows-backend
cost: { minutes: 30, tokens: 75852 }
touches:
  - captures/
  - docs/windows-native-agent-function-row.md
  - docs/windows-native-agent-special-keys.md
  - rust/crates/openblade-domain/src/special_keys.rs
  - rust/crates/openblade-platform-windows/src/reactive_input.rs
  - rust/crates/openblade-platform-windows/src/reactive_input/tests.rs
  - tools/openblade-windows-host/src/session_native/special_keys/input/tests.rs
  - rust/crates/openblade-domain/tests/special_keys_vectors.rs
  - tests/OpenBlade.SessionAgent.Tests/FunctionKeyObservationNativeVectorTests.cs
  - tests/OpenBlade.SessionAgent.Tests/SpecialKeyActionExecutorTests.NativeVectors.cs
---

## Decided
Report 4 (the Razer key report) is an unordered snapshot of held key IDs since main PR #1077: Fn is 0x0A or 0x0B in any slot, M3/M4/M5 are found anywhere with M3>M4>M5 precedence, and the decoder refuses reports over 64 bytes. The native Raw Input sink cuts reports to exactly the decoder bound (REPORT_BYTES = special_keys::RAZER_KEY_REPORT_MAX), as managed ProcessHid copies 64 bytes.

## Tried and ruled out
A 65-byte row in function-key-vectors.json: the host vector test replays through Report::new, which cuts to 64 bytes, so the row can never match managed's decoder-level result. Keep >64 cases at the domain decoder level (special_keys_vectors.rs, special-keys hid rows).

## Watch out
When porting Rz09_0581PerformanceShortcutRawHidInput or Rz090528FunctionPInputState, use the same snapshot rule (IsFunctionHeld, ContainsKey 0xD3), not report[1]/report[2]. M1/M2 keyboard reports and Rz09_0581DefaultLaptopKeyRawHidInput stay positional. Running the managed vector tests with --no-build reads the stale copied JSON in bin/.
