---
title: Distinguish source-reviewed models from tested firmware baselines in issue 1032
author: Jack
date: 2026-12-02
touches:
  - Directory.Build.props
  - src/OpenBlade.Tray.Core/MainViewModel.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.DynamicFanRanges.cs
  - tests/OpenBlade.Tray.Tests/MainViewModelTests.cs
---

## Decided
Issue #1032 shows a false Dashboard and About hardware warning on the source-reviewed RZ09-0409 (1532:0276). The warning compared the model with a catalog of physical firmware baselines. Skip that comparison for cataloged source-reviewed models with model-scoped firmware status, independently of the service's control-access state.

## Tried and ruled out
The 0.77.1 diagnostic archive was captured before the unsuccessful 3700 RPM Fixed request. It confirms AC, Balanced, Automatic, verified identity and the configured 3400–5200 RPM envelope. It contains no attempt, live fan metadata, paired target results or proof of firmware rejection. The #949 inventory also recorded no control operations. An export made immediately after the failure or a reviewed exact-model observation can identify the failing stage.

## Watch out
A configured fan envelope is separate from the range the firmware reports at submission. Actual fan RPM and saved targets are separate fields. The exact-model lighting sources establish independent brightness and logo controls. Keyboard effects later shipped without readback through the shared intent-only path (see the 2026-12-05 RZ09-0409 learning). ModelScoped firmware status alone does not establish verified HID or active control access.
