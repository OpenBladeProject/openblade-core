---
title: Separate AC preferences from charger wattage on unclassified external power
author: Jack
date: 2026-12-26
branch: fix/display-external-power
touches:
  - Directory.Build.props
  - docs/synapse-adapter-wattage.md
  - src/OpenBlade.Contracts/PerformancePowerSourcePolicy.cs
  - src/OpenBlade.Session/DisplayAutomationCoordinator.cs
  - src/OpenBlade.Session/ThxAudioAutomationCoordinator.cs
  - src/OpenBlade.Session/WindowsPowerModeAutomationCoordinator.cs
  - src/OpenBlade.SessionAgent/Blade18FnActionExecutor.cs
  - src/OpenBlade.SessionAgent/ServiceLightingIdlePolicyLoop.cs
  - src/OpenBlade.SessionAgent/ServiceReactiveLightingLoop.cs
  - src/OpenBlade.Tray.Core/MainViewModel.IndependentLighting.cs
---

## Decided
Use PowerSourcePolicy.ProfileSource for saved preferences and Session Agent host features. Current verified, active, unblocked Windows external presence selects AC when wattage is unknown, including a retained presentation. Confirmed low power and battery keep their own profiles.
## Tried and ruled out
Do not classify the adapter as sufficient or use this slot for firmware admission. Issue #1114 reported a failed adapter query without wattage, not an unmapped wattage value.
## Watch out
StatusMetadataEqual must compare ExternalPowerPresent even when the raw source and revision-independent fields are unchanged. Update both tray and agent display contexts together, including Fn refresh. A saved preference is not proof of hardware application.
