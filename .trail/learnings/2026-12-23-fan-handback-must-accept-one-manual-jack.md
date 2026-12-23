---
title: Fan handback must accept one manual flag shared by both fans
author: Jack
date: 2026-12-23
branch: fix/automatic-fans-on-unread-charger
touches:
  - src/OpenBlade.Protocol/ProductionBatteryPort.cs
  - tests/OpenBlade.Protocol.Tests/ProductionBatteryPortTests.UnclassifiedExternal.cs
---

## Decided
0528 and 0581 firmware appears to keep one manual flag for both fan channels: the 0528 MCU caches a single mode and flags pair, and the 0581 notes list one EC flag index. Zone two can therefore read Automatic as soon as the zone one write is accepted. RequireOwnedStopReleaseStageAsync now accepts that after the first write. It still stops on a changed mode, or on a channel that reads manual again after its own write. This serves both the unread-charger handback and the owned Battery Saver Fan Stop release.

The fake OrdinaryAcSession has SharedManualFlag, and both releases are tested with it on and off.

## Tried and ruled out
Dropping the reread before zone two. It is what stops a mode changed by another program from being written back between the two writes. A change after the last reread can still slip through, because a read and a write are not atomic.

## Watch out
A fake with independent zone flags hides this. The result was an uncertain outcome after one write, which the service then resolved by readback.
Correction to the earlier learning on the plain fan path: "nothing changed on battery" is true only for the coordinator route. Source-reviewed laptops without per-preset fan ranges now also reread the mode before a battery-mode handback on every power source.
