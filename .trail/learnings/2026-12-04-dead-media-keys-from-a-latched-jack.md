---
title: Dead media keys from a latched function-row driver worker fault
author: Jack
date: 2026-12-04
branch: claude/media-keys-root-cause-ee8d6b
cost: { minutes: 6, tokens: 179399 }
---

## Decided
Dead media keys on RZ09-0581 at 2026-12-04T20:34Z (installed a846f170) were a function-row driver worker fault, not a killed agent. The worker hit `InputFailed` (stage InputLoop), which only `FunctionRowDriverInputProcessor.Handle`'s catch produces. Any worker failure that is not a clean pause, context pause or killed stall latches the ownership journal (`RecoveryRequired`). The supervisor then never rearms, so the F-row stays unmapped until an explicit retry or a reboot. The concurrent HeartbeatTimeout was incidental: the worker was already in Cleanup.
Hooks were reconciled (`keyboard-driver-owned-<pid>.json` lists no hooks), so an explicit retry (switch function-row handling away from Razer driver and back) releases the journal, as it did on 2026-12-02 20:48Z.

## Tried and ruled out
The exception type cannot be recovered. `RecoveryRequiredFailure` keeps only the worker's Reason, Stage and Context, the worker has no log, and the supervisor overwrites the worker's status. No System or Application events at that minute, and no FailFast. Three candidates remain: (a) `FunctionRowDriverContext.Publish` QueueRejected, (b) `DriverKeyboardOutput.SendFunctionRow` throwing on TargetChanged when focus moves between decide() and the transport's canSubmit, which can span a full admission (refused before submission, yet latched as uncertain), (c) a SendInput IOCTL timeout (250 ms plus a cancel wait of up to 1 s). The 1.45 s heartbeat gap before Cleanup fits (c) best.

## Watch out
Copy the worker's ExceptionType into the RecoveryRequired context before the next occurrence. Otherwise this cannot be told apart again. Case (b) is a real gap: Alt+F4 key-up after the window closes can hit it.
