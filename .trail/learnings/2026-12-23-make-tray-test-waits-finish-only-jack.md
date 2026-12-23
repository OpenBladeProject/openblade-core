---
title: Make tray test waits finish only between updates
author: Jack
date: 2026-12-23
branch: fix/tray-test-threading
cost: { minutes: 25, tokens: 117631 }
touches:
  - tests/OpenBlade.Testing/AsyncTest.cs
  - tests/OpenBlade.Tray.Tests/CapabilityPresentationTests.cs
  - tests/OpenBlade.Tray.Tests/MainViewModelTests.cs
  - tests/OpenBlade.Tray.Tests/TelemetryMainViewModelTests.cs
  - CHANGELOG.md
  - docs/source-reviewed-blade-models.md
---

## Decided
Tray test waits only succeed between view model updates. RecordingDispatcher and the two ImmediateDispatcher classes run updates under a static UiUpdateLock, and WaitUntilAsync checks its condition with AsyncTest.BetweenUpdates on the same lock. This replaces fixing one test at a time with PublishStatusAndWaitAsync. No production change: the app runs commands and updates on the UI thread.

## Tried and ruled out
A plain stress loop: 3,700 rounds without a crash, because an update finishes before the 10 ms poll looks again. Sleeping 5-20 ms in a PropertyChanged handler for IsConnected and ConnectionStatus reproduced the hosted IndexOutOfRangeException in about 1 of 80 rounds. With the lock: 0 of 1,555.

## Watch out
HasAppliedServiceState and IsConnected change early in ApplyStatusCore, so they never mean the update is finished. The crash often shows up later, in MarkDisconnected or DisposeAsync, because the dictionary is already damaged.
A new test class with its own dispatcher for MainViewModel needs the same lock.
