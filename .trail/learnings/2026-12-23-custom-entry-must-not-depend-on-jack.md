---
title: Custom entry must not depend on whether the stored levels are offered
author: Jack
date: 2026-12-23
branch: fix/rz09-0330-cpu-boost
cost: { minutes: 26, tokens: 500231 }
touches:
  - Directory.Build.props
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-blade-models.md
  - docs/source-reviewed-blades-2019-2020.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Protocol/CustomPerformanceProtocol.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.Custom.cs
  - src/OpenBlade.Protocol/ProductionBatteryPort.cs
  - src/OpenBlade.Protocol/SourceReviewedBladeModels.cs
---

## Decided
A stored CPU/GPU pair that a model does not offer reads as Custom with unknown levels, on all three backends, and the first level write replaces it. That covers CPU 0-4 with any GPU level the model offers: Boost on RZ09-0330, High/High on RZ09-0482 and RZ09-0530, and Synapse's overclocking level 4. RZ09-0528 and RZ09-0581 had the same problem only while Custom was active: the read failed and poisoned the port.

RZ09-0509 (product 696) now offers CPU Boost. Its Custom panel is identical to product 695's after normalising minified names, and it sends the clicked value through 0D/07. This replaces the earlier decision that it stops at level 2.

## Tried and ruled out
Offering Boost on RZ09-0330. Synapse lists it without a check, but Razer documents an EC update for it, and no reviewed query confirms that version. Accepting a stored 3 does not need Boost to be offered.

## Watch out
isCPUBoost is not the only way a page offers level 3: product 622 passes a 0-3 value table through specificCustomModeValue instead. CustomPerformanceSettings throws for level 4, so check the raw level before building it.
