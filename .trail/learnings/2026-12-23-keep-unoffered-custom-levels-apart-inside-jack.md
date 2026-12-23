---
title: Keep unoffered Custom levels apart inside the service
author: Jack
date: 2026-12-23
branch: fix/unknown-custom-levels
cost: { minutes: 30, tokens: 324919 }
touches:
  - CHANGELOG.md
  - docs/source-reviewed-blade-models.md
  - tests/OpenBlade.Service.Tests/HyperBoostOwnershipJournalStoreTests.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.UnofferedCustomLevels.cs
  - src/OpenBlade.Tray.Core/MainViewModel.cs
  - tests/OpenBlade.Tray.Tests/MainViewModelTests.cs
  - src/OpenBlade.Tray/App.DeveloperHarness.cs
  - Directory.Build.props
  - src/OpenBlade.Tray/MainWindow.xaml
  - src/OpenBlade.Tray/MainWindow.xaml.cs
---

## Decided
The service keeps the real CPU/GPU pair when a model does not offer it: UnofferedCustomPerformance on ConfirmedDeviceState and ProductionPerformanceFanState. It is JsonIgnore, so IPC stays unchanged and clients see Custom with null CustomPerformance. This settles the four comparisons PR 1106 left open. Both null still means "not read" and corrects nothing.
The HyperBoost journal stores the pair as an optional field and stays at schema 8, because older versions ignore it but would block writes on schema 9. A journal with Custom and no levels is accepted only by the user's own retry.

## Tried and ruled out
Reproducing the half-applied change on ExperimentalBladePort: it always steps through offered pairs, so only the validated port can leave one. The test uses the shared service path.
A placeholder for the wide selector: ResponsiveChoiceSelector already switches to its compact form when nothing is selected.

## Watch out
ThermalConvergenceLedger compares the reserved state with what it reads back from disk. A JsonIgnore field on ConfirmedDeviceState must be cleared in Reserve, or every automatic restore blocks itself with "reservation changed before submission".
MainViewModel.PresentPerformance clears AreCustomLevelsUnknown, so a rollback after a refused request must set it again from the last confirmed state.
