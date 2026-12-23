---
title: Stored Synapse Custom levels 3 and 4 blocked Custom mode
author: Jack
date: 2026-12-22
branch: fix/custom-mode-stored-levels
cost: { minutes: 28, tokens: 702280 }
touches:
  - Directory.Build.props
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-blade-models.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Contracts/DeviceState.cs
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
  - src/OpenBlade.Contracts/Profiles.cs
  - src/OpenBlade.Protocol/ExperimentalBladeModels.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.Custom.cs
---

## Decided
RZ09-0529 (product 711) admits CPU and GPU level 3 in every pair: its performance page passes isMaxCpuSupported and isMaxGpuSupported, lists Max as value 3 for both, and sends the clicked value unchanged through 0D/07. OpenBlade shows it as Boost. No other reviewed model admits GPU level 3.

A stored CPU level 4 no longer blocks entering Custom, changing its levels, or leaving it, on all 20 source-reviewed models that offer Custom. Level 4 is the constant Synapse stores while CPU overclocking is on. Every one of their pinned 6737 modules also writes it briefly before the requested CPU level and replaces it directly. State reads still reject it, and OpenBlade never writes it.

GPU Boost needed profile schema 29, export schema 20 and IPC protocol 94, because older builds refuse it.

## Tried and ruled out
The earlier claim that both Blade 18 models stop at level 2 holds only for RZ09-0509. On RZ09-0529 the native overclocking switch and the Max level are separate controls.

## Watch out
The report that started this did not contain the failed attempt or the stored levels, so which of the two levels the laptop had is not known. While the laptop sits in Custom at level 4, the state read is rejected and the tray cannot confirm the thermal state; only entry from another preset is known to be reachable from the tray.
