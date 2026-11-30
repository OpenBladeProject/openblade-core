---
title: "Write-only mic indicator uncertainty is advisory, not a global pause"
author: Jack
date: 2026-11-29
branch: fix/mic-indicator-uncertain-write
cost: { minutes: 15, tokens: 212051 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - src/OpenBlade.Service/LaptopControlExecutor.cs
  - src/OpenBlade.Service/LaptopControlPendingStore.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.LaptopControlRecovery.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.LaptopJournalCleanup.cs
---

## Decided
Issue #1024 / PR #1025 reverses the 2026-11-02 rule that an ambiguous MicrophoneMuteIndicator submission keeps laptop-control writes paused. The indicator has no getter, so a ReconciliationRequired entry could never resolve and permanently blocked every control write across restarts. Write-only controls (LaptopControlPendingEntry.IsWriteOnly) are now journaled as advisory (ReconciliationRequired false); BlocksWrites ignores them, which also neutralizes legacy blocking entries on load without a migration write. An uncertain indicator write returns Failed with StopFurtherWrites false, and the next indicator request supersedes the entry. Readback-capable one-shot controls keep reconcile-by-readback and no automatic replay.

## Tried and ruled out
Rewriting legacy entries during ReconcileAsync: unnecessary, since BlocksWrites already treats them as advisory and the next indicator write replaces them. Reclassifying ProductionBatteryPort.EnsureUsableForWrite's poisoned-session Indeterminate as KnownNotApplied: shared protocol behavior, out of scope.

## Watch out
Any new one-shot control without a getter must be added to IsWriteOnly, or it recreates the dead end. The journal-cleanup tests used the mic indicator as a stand-in for a blocking entry; they now use StartupAnimation and must null StartupAnimationEnabled in AfterOneShotSet, because CountingBladeDevice sets state before throwing OneShotFailure. On this host the native build needs a rustc/cargo shim: the 1.99.1 toolchain exists under ~/.rustup but there are no rustup proxies, and Build-NativeDevelopment.ps1 calls `rustc +1.99.1`.
