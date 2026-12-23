---
title: "Manual fans in a leftover Synapse battery mode: Automatic must keep the mode"
author: Jack
date: 2026-12-23
branch: fix/fans-from-battery-modes
touches:
  - src/OpenBlade.Protocol/ExperimentalBladePort.Fans.cs
---

## Decided
With manual fans set, presets on models with preset fan ranges require Automatic fans first. In a raw 3 or 6 mode the model does not offer, the Automatic write was refused too, so nothing worked. SetExperimentalFansAsync now writes the same mode back with flag 0 when the target is Automatic, on every source-reviewed model. Synapse pairs any mode with the fan flag and uses flag 0 for automatic fans; all 38 products are in evidence/source-reviewed-blades/2026-12-22-automatic-fans-from-battery-modes.json. This closes the case the earlier leftover-battery-mode learning left as is.

## Tried and ruled out
Selecting Balanced as part of the handback. It would change the mode the user did not ask to change, and on battery it is not needed.

## Watch out
Manual fan speeds stay refused in those modes. Products 586 and 616 keep this Synapse code in a 2592 chunk, not 6737.
