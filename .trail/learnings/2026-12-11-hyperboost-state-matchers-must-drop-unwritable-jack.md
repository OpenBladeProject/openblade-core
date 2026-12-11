---
title: "HyperBoost state matchers must drop unwritable GPU tuning too (#1069 follow-up)"
author: Jack
date: 2026-12-11
branch: fix/gpu-tuning-unadmitted-gpu-restore
cost: { minutes: 17, tokens: 68257 }
touches:
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.HyperBoostUnadmittedGpu.cs
  - src/OpenBlade.Service/ServiceControlRuntime.cs
---

## Decided
- After publishing an unadmitted GPU's tuning as ObservedOnly, the HyperBoost state matchers (`ConfirmedStateMatchesHyperBoostTransitionBaseline`, `…RestoreIntent`, `…RecoveredIntent` in ServiceControlRuntime) still compared the saved tuning with offsets that GPU never reports, so a restore journal without a recorded recovery baseline stayed blocked. They now go through `WithoutUnwritableGpuClockTuning`, which drops tuning only when `GpuOverclock` is non-null and not ReadWrite.

## Tried and ruled out
- Dropping tuning when the capability is null as well: an experimental pause and the resume window publish null for an admitted GPU whose OpenBlade offsets may still be applied, so null keeps the tuning.

## Watch out
- With a disabled tuning, the runtime test fake's default reset skips `GpuClockSetCalls`, so a "no GPU writes" assertion can't fail in that case.
