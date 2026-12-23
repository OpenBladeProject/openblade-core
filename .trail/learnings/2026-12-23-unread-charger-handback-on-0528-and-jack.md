---
title: Unread charger handback on 0528 and 0581 needs the plain fan path
author: Jack
date: 2026-12-23
branch: fix/automatic-fans-on-unread-charger
touches:
  - docs/synapse-adapter-wattage.md
  - evidence/source-reviewed-blades/2026-11-14-unclassified-external-thermal.json
  - src/OpenBlade.Protocol/ExperimentalBladePort.Fans.cs
  - src/OpenBlade.Protocol/ProductionBatteryPort.cs
  - src/OpenBlade.Service/ControlCoordinator.cs
  - src/OpenBlade.Service/ServiceControlRuntime.cs
  - tests/OpenBlade.Protocol.Tests/ProductionBatteryPortTests.UnclassifiedExternal.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.UnclassifiedExternal.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.UnclassifiedExternalPower.cs
---

## Decided
The first version of the unread-charger fix (raw 3 or 6, manual fans to Automatic) still failed on 0528 and 0581 when the service had started on that charger, or after any explicit choice there. In both cases ProjectUnclassifiedIntent makes the previous fan state manual, so ControlCoordinator took the direct path that returns fans to Automatic by writing the performance preset. The port refuses battery presets on unclassified power. The coordinator now takes the plain fan handback when power is unclassified and the intent is a battery mode. On battery, and for ordinary presets, nothing changed.

Both ports also reread the mode right before each handback write, so a mode that another program changed meanwhile is never written back.

## Tried and ruled out
Skipping the preset write for battery modes on every power source. On battery the preset write is admitted and works, so the gate stays on unclassified power.

## Watch out
A service test for these two laptops needs SupportsDirectManualFanTransitions = true and ReportsPerformanceWithManualFans = false. With the second one true, the direct preset path is never taken and the bug stays hidden.
src/OpenBlade.Protocol files are declared eol=lf in .gitattributes, while other sources are CRLF in a Windows checkout. Converting them to CRLF fails the build with IDE0055 on unrelated lines, and a dotnet vstest after that failed build silently runs the old binaries.
