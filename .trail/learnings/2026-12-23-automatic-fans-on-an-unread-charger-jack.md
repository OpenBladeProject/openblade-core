---
title: Automatic fans on an unread charger in a leftover battery mode
author: Jack
date: 2026-12-23
branch: fix/automatic-fans-on-unread-charger
touches:
  - Directory.Build.props
  - docs/synapse-adapter-wattage.md
  - evidence/source-reviewed-blades/2026-11-14-unclassified-external-thermal.json
  - src/OpenBlade.Protocol/OrdinaryThermalPowerAdmission.cs
  - src/OpenBlade.Protocol/ProductionBatteryPort.cs
  - src/OpenBlade.Service/ServiceControlRuntime.cs
  - tests/OpenBlade.Protocol.Tests/ProductionBatteryPortTests.UnclassifiedExternal.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.UnclassifiedExternal.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.UnclassifiedExternalPower.cs
---

## Decided
On a charger whose wattage cannot be read, manual fans in raw 3 or 6 may return to Automatic on every supported laptop. The write keeps the mode and clears the manual flag. Three gates had to agree: the OrdinaryThermalPowerAdmission whitelist (operation Fans, flag 0 only), the fan path in ProductionBatteryPort for 0528 and 0581, and ValidateThermalOverrideCombination in the service, which validated the leftover mode as if the user had asked for it. Synapse supports it: after a failed adapter read its helper returns not low power, so the ordinary setter writes the mode it was given. This closes the limit left open by the earlier manual-fans learning.

## Tried and ruled out
Admitting raw 3 and 6 for the Performance operation too. That would select a battery mode on unknown power, which nobody asked for.

## Watch out
The block on 0528 and 0581 said it stopped selecting a battery preset, but it also caught the plain handback. Entering manual fans in those modes, and target-only updates, must stay refused there. The November evidence record holds the full Synapse excerpts for eight models whose files are no longer on disk.
