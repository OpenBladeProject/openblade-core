---
title: Wait for a signal only the new status sets
author: Jack
date: 2026-12-23
branch: fix/tray-test-threading
cost: { minutes: 6, tokens: 131207 }
touches:
  - tests/OpenBlade.Tray.Tests/MainViewModelTests.OneShotReadbacks.cs
  - tests/OpenBlade.Tray.Tests/MainViewModelTests.cs
---

## Decided
The UiUpdateLock barrier only helps once an update is running. If the awaited condition already holds before Publish, the wait returns before the new status is applied, and the next command can still race with it. Give that status a distinct Message and wait for ConnectionStatus to equal it, then assert the unchanged property. Three waits in MainViewModelTests needed this.

## Tried and ruled out
Relying on the barrier alone, as "Make tray test waits finish only between updates" suggests. OneShotFirmwareActionShowsRequestedValueWhileReadbackIsLoading waited for IsFunctionKeyFieldLoading, which was already true, and still overlapped the update in most instrumented repetitions.

## Watch out
Correction to that learning: HasAppliedServiceState is set after ApplyStatusCore returns, not early in it. It stays true afterwards, so it says nothing about later updates.
