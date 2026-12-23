---
title: Cooling pad recovery flag stuck after shutdown was a skipped status publication
author: Jack
date: 2026-12-22
branch: fix/cooling-pad-stale-status
---

## Decided
CoolingPadShutdown_DuringTheFirstApplyStillHandsThePadBack failed now and then (RecoveryRequired true at the end) because of a product race, not the test's 500 ms delay. PublishCoolingPadStatus compared the published and current pad status outside statusPublishGate. While the interrupted apply was publishing "recovery required", shutdown's restored status equaled the one published before the apply, so shutdown skipped it as unchanged and the older status stayed. The comparison now runs under the gate. PublishIfChanged also keeps the published CoolingPad, because about 130 callers send a whole status they read earlier and could roll it back.

## Tried and ruled out
Eight repeats of the cooling pad tests alone all passed; the race shows under full-suite load. The pad itself was always restored, so CoolingPadControlRuntime needed no change.

## Watch out
A test for this race must hold pad.Restore until the apply has picked up the status it publishes; otherwise the apply already reads the restored status and the test passes without the fix.
