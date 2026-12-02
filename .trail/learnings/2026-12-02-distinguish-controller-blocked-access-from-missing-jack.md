---
title: Distinguish controller-blocked access from missing laptop in issue 1031
author: Jack
date: 2026-12-02
branch: fix/1031-controller-troubleshooting
touches:
  - src/OpenBlade.Service/ServiceControlRuntime.cs
  - src/OpenBlade.Tray.Core/MainViewModel.cs
  - src/OpenBlade.Tray.Core/Properties/Resources.qps-ploc.resx
  - src/OpenBlade.Tray.Core/Properties/Resources.resx
  - src/OpenBlade.Tray.Core/Properties/Resources.ru-RU.resx
  - src/OpenBlade.Tray.Core/Properties/Resources.zh-CN.resx
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.cs
  - tests/OpenBlade.Tray.Tests/MainViewModelControllerAvailabilityTests.cs
---

## Decided
Issue #1031 diagnostics identify a source-reviewed Blade 16 (2023), RZ09-0483 / 1532:029F. Its exact Windows host identity matched. The source-reviewed backend stopped at ConflictCheck before HID enumeration. Troubleshooting should point to running Razer software generally, and deferred lighting restoration should report that access is pending.

## Tried and ruled out
The controller inventory showed Chroma and Razer Gaming services, with no Synapse process named. The bundle does not identify which individual service blocked the probe, establish a missing HID interface, or justify an exception to the controller check. The prior #950 fix already presents this snapshot as Controls unavailable.

## Watch out
An unsuccessful verification may reflect a controller block or another temporary access issue. Preserve the controller check and distinguish exact host recognition from control-interface verification and physical validation.
