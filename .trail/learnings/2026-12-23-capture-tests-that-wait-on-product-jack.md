---
title: Capture tests that wait on product pool work use a longer limit
author: Jack
date: 2026-12-23
branch: test/capture-dispose-timing
touches:
  - tests/OpenBlade.Capture.Tests/CpuVoltageSessionTests.cs
  - tests/OpenBlade.Capture.Tests/So6120GuardianIntegrationTests.cs
  - tests/OpenBlade.Capture.Tests/So6120SilentPwmCommandTests.cs
---

## Decided
Four more Capture tests wait on pool work that BlockingCall.Start cannot take over, because product code or an async continuation queues it: CallerStopDuringApprovalIsCancellationRatherThanDecline, BlockingConsoleReaderCannotOutliveApprovalDeadline, CleanupCanDrainOwnerOutputWithoutConcurrentEvidenceReads and the close reply test at the top of CpuVoltageSessionTests. They only use the longer BlockingCall.Limit.

## Watch out
Keep that limit below the 60 second default approval timeout in So6120SilentPwmCommand.ConfirmAsync. Above it, the caller stop test could no longer tell a cancellation from the approval running out.
