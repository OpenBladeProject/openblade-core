---
title: Custom at stored Synapse level 4 reads as levels unknown
author: Jack
date: 2026-12-22
branch: fix/custom-mode-stored-levels
cost: { minutes: 28, tokens: 400753 }
touches:
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-blade-models.md
  - docs/zh-CN/experimental-blade-support.md
  - evidence/source-reviewed-blades/2026-12-22-custom-stored-levels.json
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
  - src/OpenBlade.Contracts/Profiles.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.Custom.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.Fans.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.HyperBoost.cs
---

## Decided
A laptop already in Custom at CPU level 4 (Synapse's overclocking level) now reads as Performance=Custom with CustomPerformance=null on the source-reviewed port. This replaces the rejected state read described in "Stored Synapse Custom levels 3 and 4 blocked Custom mode". Rejecting the read made the service coordinator refuse every change before the port was asked, and it kept a write pause from ever being resumed after an interrupted entry.

IPC protocol 94 accepts that state only for confirmed state. Desired state still needs levels. The protocol 51 projection shows performance as unknown. HyperBoost entry from Custom is refused while the levels are unknown, because exit has to restore them.

OrdinaryThermalPowerAdmission must allow every level a model offers for both clusters. It capped the GPU at 2, so GPU Boost on unclassified external power was refused after Custom had already been entered.

GPU Boost also needed manual override schema 11.

## Tried and ruled out
Admitting level 4 only in the port's own setters. Port tests passed, but the real service path reads state first and still failed. Test stored-level changes through ServiceControlRuntime, not only the port.

## Watch out
The Io fake in ExperimentalBladeBatteryIntegrationTests used to ignore 0D/07 writes. It stores them now, so Custom level readback works there.
