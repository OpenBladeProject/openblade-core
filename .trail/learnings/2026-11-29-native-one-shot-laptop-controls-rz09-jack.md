---
title: Native one-shot laptop controls (RZ09-0581)
author: Jack
date: 2026-11-29
branch: feat/native-one-shot-laptop-controls
touches:
  - ".github/workflows/rust.yml"
  - rust/crates/openblade-protocol/Cargo.toml
  - rust/crates/openblade-protocol/src/lib.rs
  - src/OpenBlade.NativeCustody/NativeArtifact.cs
  - tests/OpenBlade.Deployment.Tests/WindowsNativeEpochTests.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.NativeCapabilityRecordVectors.cs
  - tools/openblade-windows-host/Cargo.toml
  - tools/openblade-windows-host/build.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance.rs
  - tools/openblade-windows-host/src/discovery/hid_lease/performance/device_mode_guard_tests.rs
---

## Decided

- Native `applyOneShotLaptopControl` (feature `service-one-shot-laptop-controls-v1`, RZ09-0581 only) follows managed `LaptopControlExecutor`: interactive control-session caller, the pending record saved before submission, a checkpoint right before the setter, readback for the three readable controls, stop-on-ambiguity, and a tombstone on mismatch that is never replayed.
- The pending record `laptop-control-pending.json` lives in the same owner custody as the thermal journal. Only the generation that activated that custody writes it, by compare-and-swap on the bytes it read. A leftover `.pending` stage refuses reads and is kept as evidence.
- Reconciliation runs at the next one-shot request (read-only getters, then `Blocked` with the managed pending message), not during observation.
- The gate checks only that the control is listed in the identified `oneShotLaptopControls` capability, plus a fresh capture, `verify_health`, `authorize` and the job checkpoints. Native `writesBlocked` is true on almost every status and `deviceVerified` is false on retained publications, so managed's `DeviceVerified && !WritesBlocked` cannot be copied literally.
- Native packaging refuses the feature and its marker by name (Rust `native_package.rs`, C# `NativeArtifact.cs`) until attended RZ09-0581 validation.

## Tried and ruled out

- Gating on the published `writesBlocked`/`deviceVerified`: this refuses every request in the test rig and in production.
- `rig.observe` alone does not publish an identified capability record. Use getStatus followed by an observeState request.

## Watch out

- The `every group` row of `tests/data/capability-record-vectors.json` feeds `diagnostic-export-native.json`. When a capability fragment is added, regenerate both files (`OPENBLADE_REGENERATE_NATIVE_DIAGNOSTIC_ARCHIVES`, plus the C# vector generator) and rerun the managed reader test.
- `OneShotLaptopControl::of` and `function_key_wire` are needed only with the feature or in tests. Without the cfg gate, clippy fails on every other lane.
- `laptop_control_guard_tests` pins the setter users, the job builders and the codec rows. `device_mode_guard_tests` counts `RazerReport::create` sites, so a new codec must be listed there too.
- Each `Attempt::checkpoint` authorizes twice, once on each side of the port verification, and the mutation Reader authorizes three times before a recipe runs. `a_refusal_before_the_setter_saves_nothing_or_restores_the_record` pins that count (1 + 5 + 2), so a change to the shared Reader moves it. It is the only test that catches a removed first in-recipe checkpoint.
- The reconciliation re-check in `execute` cannot be reached while the gate lock is held. A mutant that removes it survives. It is kept as managed's `ExecuteAsync` reload, as defence in depth.
