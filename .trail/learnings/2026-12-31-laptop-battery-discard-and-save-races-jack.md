---
title: Laptop battery discard and save races from the PR 1119 review
author: Jack
date: 2026-12-31
branch: fix/laptop-charge-limit-save
cost: { minutes: 36, tokens: 584610 }
touches:
  - CHANGELOG.md
  - src/OpenBlade.Tray.Core/MainViewModel.cs
  - src/OpenBlade.Tray/MainWindow.xaml
  - tests/OpenBlade.Tray.Tests/MainViewModelLaptopBatteryDraftTests.cs
  - tests/OpenBlade.Tray.Tests/MainViewModelTests.cs
  - tests/OpenBlade.Tray.Tests/WinUiShellContractTests.cs
  - Directory.Build.props
  - docs/README.md
  - src/OpenBlade.Tray.Core/ActiveProfileDraftState.cs
---

## Decided
- Battery restores in the tray require an `Applied` result per write. `RunOperationAsync` returns true for `Blocked` and `Stored`, so it cannot decide whether a draft may be cleared.
- Saves and restores capture `batteryDraftRevision` and clear only what they covered, because battery controls stay usable while they run.
- A limit recovered from the service status is dropped when the service stops reporting it. A limit applied in this tray stays pending.

## Tried and ruled out
- Making the battery controls wait on `profilePersistenceGate`: it covers saves but not discards, which do not take the gate.
- Comparing values instead of revisions: applying the same limit again during a discard would look settled.

## Watch out
- Models without 100 in `ChargeLimits` block a limit write while protection is off, so a restore may need protection on, the limit, then off.
- The tray checks the power source before each battery write, but the service resolves the source itself. A change between that check and the write is still possible; closing it needs an IPC field.
