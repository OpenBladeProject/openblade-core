---
title: "Guardian notification test waited on live status, not publication"
author: Jack
date: 2026-12-10
branch: fix/guardian-notification-test-race
cost: { minutes: 19, tokens: 127148 }
touches:
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.GuardianFanStop.cs
---

## Decided
GuardianNotificationPublishesAutonomousAutoWithoutFanCurveMaintenanceOrAnotherWrite flaked in CI (runs 44684507897 and 48436561473, attempt 1). GetStatus projects FanStopController status, so it reads Automatic as soon as the pump's ReconcileAsync accepts the released snapshot. The history record comes later, from PublishFanStopOutcome in MaintainFanStopAsync's finally, after ObserveAutomaticFanStopCompletion and an awaited RefreshAsync. The test now waits for the history record, then asserts the state. No production change: one publication per pass, under operationGate, is intended.

## Tried and ruled out
Treating it as a production ordering bug. History is diagnostics; nothing reads it as a fence for the projected status.

## Watch out
Any test that polls GetStatus().FanStopStatus and then asserts history, the published snapshot, or other pump side effects has the same race. Wait on the last observable step. A temporary Task.Delay before PublishFanStopOutcome reproduces the failure on demand.
