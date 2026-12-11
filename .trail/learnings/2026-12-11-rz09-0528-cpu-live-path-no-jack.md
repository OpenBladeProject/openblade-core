---
title: RZ09-0528 CPU live path no longer pins the validation-unit SKU
author: Jack
date: 2026-12-11
branch: fix/rz09-0528-cpu-sku-variants
cost: { minutes: 11, tokens: 270022 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/rz09-0528-cpu-tuning.md
  - src/OpenBlade.Protocol/Rz090528CpuPmObservationEngine.cs
  - src/OpenBlade.Protocol/WindowsCpuPmParentPassiveBridge.cs
  - src/OpenBlade.Protocol/WindowsRz090528CpuCombinedAdapter.cs
  - src/OpenBlade.Protocol/WindowsRz090528CpuQueryAdapter.cs
  - tests/OpenBlade.Protocol.Tests/Rz090528CpuLivePowerNativeTransportTests.cs
  - tests/OpenBlade.Protocol.Tests/Rz090528CpuPmObservationEngineTests.cs
  - tests/OpenBlade.Protocol.Tests/WindowsRz090528CpuPmObservationAdapterTests.cs
---

## Decided
- PR #1071 (follow-up to #1069) removed `Sku == "RZ09-05289EN4"` from the RZ09-0528 CPU live-curve/PM host check. All four sites (CpuPmSessionIdentity.HostMatches, WindowsRz090528CpuQueryAdapter.ReadFreshAdmission, the combined CO+PPT ExactPlatform, WindowsCpuPmParentPassiveBridge) now call the shared HostMatches: Razer manufacturer + exact product name. Processor (0x1A/0x24/0), package, USB 02C6, backend pins, transport/lease and V31 PM firmware checks are unchanged.
- Before the fix a non-9EN4 RZ09-0528 saw the CPU Voltage Optimizer card published ReadWrite by model policy (BatteryValidationFactory), Refresh enabled, then every read refused at the native host check before any IOCTL; "Running optimizer changes are unavailable", Apply disabled, no writes.

## Tried and ruled out
- The host reader was never the gate: CpuVoltageModelIdentity.ReadHost is ModelScoped and reads SKU only as optional provenance. Only the four literal comparisons blocked variants.
- Left alone on purpose: OpenBlade.Capture tooling, PadlessHyperBoostLifecycleTarget (dev validation), the embedded HyperBoost-without-pad manifest Host.Sku (static manifest content), WindowsHostIdentitySource.Rz090528Identity (SKU unused under ModelScoped).

## Watch out
- Several tests used a "sku" fault as a convenient host refusal (cleanup-ordering tests in WindowsRz090528CpuPmObservationAdapterTests). They now inject a product-name mismatch; do not reintroduce SKU as a refusal fixture.
- Local build in a worktree without rustup needs cargo/rustc .cmd shims that drop the `+1.99.1` argument and point at ~/.rustup/toolchains/1.99.1-*/bin.
- `trail check` flags lexical false positives on this change (IPF diagnostic, GPU D0, battery edition learnings); they are unrelated.
