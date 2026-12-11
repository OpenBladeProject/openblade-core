---
title: "Issue 1052 cold-boot block: Fan Stop Guardian fence deadlocks classification"
author: Jack
date: 2026-12-11
branch: claude/amazing-mccarthy-7be883
cost: { minutes: 4, tokens: 186871 }
---

## Decided
- Issue 1052 cold-boot variant (2026-12-10 comment) is NOT covered by PR 1058. Root cause on main is a Fan Stop Guardian deadlock: ReadFanStopServiceAdmissionAsync (ServiceControlRuntime.FanStop.cs ~189) sets TransactionResolved false whenever current.WritesBlocked is true, so a transient power-only classification block makes FanStopController.RefreshAsync (~113) Fence the controller into RecoveryRequired.
- That fence is sticky by design (ObserveGuardian: a service fence cannot be cleared by later matching state). While it holds, HandleGuardianPowerBoundaryAsync returns true, so HandlePowerSourceChangedAsync and RefreshPowerSourceClassificationAsync exit before classification, and ObserveAsync returns early. The power block never clears until service restart.
- Proposed fix (awaiting owner go-ahead): a power-only WritesBlocked should deny Fan Stop admission non-stickily, not report an unresolved transaction; plus a diagnostic for silent ExternalUnknown returns. Fan Stop admission is hardware-safety code, so Fable review.

## Tried and ruled out
- Reporter candidate 1 (silent ExternalUnknown when TryGetVerifiedDevice fails in ResolveCurrentPowerSourceAsync) explains the missing diagnostic but not the persistence: the 15 s classifier would recover it if the Guardian fence did not short-circuit it.
- ChangePowerSourceCore unchanged-source release was already ruled out in PR 1058.

## Watch out
- ResolveCurrentPowerSourceAsync has three silent ExternalUnknown exits: no verified device, outer catch-all, and a known reply that maps to ExternalUnknown (e.g. Battery right after plug-in). None records a diagnostic.
- ReadFanStopServiceAdmissionAsync itself calls ResolveCurrentPowerSourceAsync when not delegated, so an admission read can publish the very block it then treats as unresolved.
- Introduced with c27f083c (delegate Stop to a surviving guardian); reporter 0.77.1 and main both affected.
