---
title: Dead media keys from an unexplained driver worker CleanupFailed
author: Jack
date: 2026-11-28
branch: claude/media-keys-not-working-d8113c
cost: { minutes: 3, tokens: 135413 }
---

## Decided
Media keys dead on RZ09-0581 (build 9c863345, 2026-11-28 12:49 local) were a third latch path, not the killed-supervisor or killed-stall cases. The function-row driver worker exited 1 with Worker/Run/Cleanup/CleanupFailed and no context; the supervisor reconciled to zero hooks (keyboard-driver-owned-<pid>.json had Hooks=[]) and still latched RecoveryRequired because exit 1 is not clean. CleanupFailed with a null terminal failure is the fallback at SnapTapDriverLoop.cs:296-299: the loop ended with no loopFailure and stopped=false. The most likely trigger is functionContext.Failed (action guard latched, observation faulted, or the Fn source completed): the loop at :143 exits on it without recording a reason, the drain is skipped, and FunctionRowDriverContext.Stop() returns false. The worker has no trace listener, so the exception it logs is lost.

## Tried and ruled out
No supervisor stop, heartbeat timeout or Session Agent event at that time; the only nearby event was a power change at 12:44. The GpuApps TryReadProcess Win32Exception lines every 10-30 s are unrelated noise.

## Watch out
With zero owned hooks, an explicit retry (switch the function-row input method away from Razer driver and back) releases the latched journal; a reboot also works. Until functionContext.Failed records which condition fired, the next occurrence will look the same.
