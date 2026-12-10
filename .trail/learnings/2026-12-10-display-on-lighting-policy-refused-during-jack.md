---
title: "Display-on lighting policy refused during unresolved classification (#1052)"
author: Jack
date: 2026-12-10
branch: fix/power-only-block-release-after-resume
cost: { minutes: 28, tokens: 154341 }
touches:
  - Directory.Build.props
  - src/OpenBlade.Service/ServiceControlRuntime.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.ResumeLightingPolicyClassification.cs
  - tests/OpenBlade.Service.Tests/ZzProbe1052.cs
---

## Decided
- Issue #1052's root cause is the display-off lighting policy, not ChangePowerSourceCore. On main a later clean classification to the same PluggedIn source already ends the power-only block through every fresh path: the periodic classifier's unchanged branch (RetainedPowerSource), a full observation, and explicit writes such as a clean display-on. Probes covered conflict and failure variants, standby and no standby.
- What stuck: SetLightingSuppressionAsync(DisplayOff, false) returned "lighting power policy writes are blocked" when classification was unresolved and did not record the display state, so DisplayOff stayed in lightingSuppressions. RestoreLightingRendererCoreAsync skips while any suppression exists, and nothing retried, so the keyboard stayed off until a service restart cleared the in-memory set.
- Fix: the classification-blocked branch records the suppression change and pending write, as the low-power and yield branches do, and RestoreLightingRendererAsync (periodic every 15 s, resume, device arrival) makes one attempt through SetLightingSuppressionCoreAsync once WritesBlocked is false. Only another pre-submission classification refusal defers it again.

## Tried and ruled out
- Staging pendingLightingRestore with the desired lighting instead: the restore path does not record an intentional write in the drift tracker. After a display-off Off write, the next observation reads the restored Static as an external change and relinquishes the renderer ("released keyboard lighting control after a confirmed external lighting change").
- Releasing the power-only block inside ResolveCurrentPowerSourceAsync on an unchanged fresh classification: no observable gap on main, so not added (rule 8).

## Watch out
- In CountingBladeDevice, invalidation and relinquish set ConfirmedState.Lighting to null, so assert lighting through status after one observation, not through the device.
- Copy-Item keeps the old LastWriteTime: after restoring a source file for a mutant check, touch it or the incremental build silently uses the mutant.
- The Rust build needs CARGO_HOME/RUSTUP_HOME under C:\tmp\openblade-rust-1.99.1 and its cargo\bin on PATH.
