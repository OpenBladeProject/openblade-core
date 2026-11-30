---
title: Advisory write-only journal entries need their own cleanup and identity paths
author: Jack
date: 2026-11-29
branch: fix/mic-indicator-uncertain-write
cost: { minutes: 29, tokens: 141420 }
touches:
  - src/OpenBlade.Service/LaptopControlExecutor.cs
  - src/OpenBlade.Service/ServiceControlRuntime.cs
  - src/OpenBlade.SessionAgent/ServiceMuteIndicatorLoop.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.LaptopControlRecovery.cs
  - tests/OpenBlade.SessionAgent.Tests/ServiceMicrophoneMuteIndicatorLoopTests.cs
---

## Decided
PR #1025 review round (GPT-6.2 Astra). Once a write-only entry is advisory, nothing triggers the blocking-only paths. Ordinary observation therefore calls LaptopControlExecutor.RetryAdvisoryCleanupAsync for a known-unsubmitted advisory intent; blocking intents still clean up through ReconcileAsync. A record holding only write-only entries is replaced on a recovery-identity change; any readback entry or tombstone keeps the identity block. ServiceMuteIndicatorLoop (shared by the mic and playback indicators) stops resending an unchanged value after three consecutive failures until the mute state, connection or delivery changes.

## Tried and ruled out
"A poisoned battery session makes the next unrelated write Indeterminate": WindowsVerifiedBladeDeviceProvider.ExecuteProductionWriteAsync opens and disposes a fresh battery port for every write, so poisoning never reaches another request. Leave EnsureUsableForWrite's classification alone.

## Watch out
BlocksWrites masks a raw ReconciliationRequired=true on write-only entries, so tests must assert the persisted flag itself. CountingBladeDevice runs AfterOneShotSet inside the executor's try, so an Assert thrown there becomes a Failed outcome; capture in the callback and assert afterwards.
