---
title: Read-only GPU mode and native panel mode readouts
author: Jack
date: 2026-12-22
branch: feat/display-mode-readouts
touches:
  - docs/developer-guide.md
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-blade-models.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Contracts/DeviceState.cs
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
  - src/OpenBlade.Contracts/ServiceMessages.cs
  - src/OpenBlade.Protocol/ExperimentalBladeFactory.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.ObservedFeatures.cs
---

## Decided
- GPU mode and native panel mode are status-snapshot fields, not ConfirmedDeviceState fields, so they never enter drift, recovery or resume comparison.
- They are read once at the end of the first verified observation and once after resume. A failure uses up the attempt; a cancellation keeps it pending.
- Synapse's NVIDIA Control Panel guidance follows its Advanced Optimus flag, not mode 2 alone. In dedicated mode the link shows on products 672, 694, 695, 696 and 711 but not on 595, 650, 651 and 652.

## Tried and ruled out
- Offering a panel mode on RZ09-0508 or RZ09-0509. Their main bundles set the flag, but their pages place no control.
- A setter. Synapse sends 0D/09 or 0D/0E and restarts, with no readback or rollback, so recovery from a dark display is unknown.

## Watch out
- 0D/8F bit 0x02 alone does not prove a dual-mode panel. On RZ09-0509 it only gates local dimming.
- Every failed GET ends its HID session, so independent optional reads need a fresh session each, and a time budget so a silent controller does not hold the operation gate.
