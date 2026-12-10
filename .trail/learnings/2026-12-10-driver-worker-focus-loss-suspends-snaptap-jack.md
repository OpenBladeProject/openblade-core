---
title: "Driver worker: focus loss suspends SnapTap priority, desktop loss pauses"
author: Jack
date: 2026-12-10
branch: fix/function-row-driver-foreground-pause
cost: { minutes: 19, tokens: 245512 }
touches:
  - Directory.Build.props
  - docs/snap-tap.md
  - src/OpenBlade.SessionAgent/DriverKeyboardOutput.cs
  - src/OpenBlade.SessionAgent/SnapTapDriverInputProcessor.cs
  - src/OpenBlade.SessionAgent/SnapTapDriverLoop.cs
  - src/OpenBlade.SessionAgent/SnapTapDriverSupervisor.cs
  - src/OpenBlade.SessionAgent/WindowsInputDesktop.cs
  - src/OpenBlade.SessionAgent/WindowsThxForegroundSource.cs
  - src/OpenBlade.Tray.Core/SnapTapRuntimeStatus.cs
  - tests/OpenBlade.SessionAgent.Tests/DriverKeyboardOutputTests.cs
---

## Decided
"Media keys dead until I click somewhere" (RZ09-0581, Razer-driver function row) came from the driver worker treating a missing focused window as a reason to stop. It took a ForegroundUnavailable clean pause in the input loop, and the fresh worker then waited in AllReleased/Released for a foreground keyboard layout before subscribing again. The owner log had 348 such pauses; once the worker sat in the pre-hook wait for 45 minutes with no foreground. A live probe settled the media path: with GetForegroundWindow()=0 on the ordinary desktop, SendInput VK_VOLUME_MUTE still toggled the endpoint mute.
Now the worker tells two cases apart. If this thread's desktop still receives input (GetUserObjectInformation UOI_IO on GetThreadDesktop) but nothing has focus, it only turns SnapTap priority off (DecideFocusLoss -> SuspendPriority) and keeps the subscription. A/D then go through DriverKeyboardOutput.SendPassThrough, focus-free and stop-only, like forwarded function-row keys. If another desktop has the input (lock screen, UAC), the old clean pause remains, renamed InputDesktopUnavailable. AllReleased requires the input desktop before and after the key scan, not a foreground layout.

## Tried and ruled out
Removing the foreground gate everywhere (first draft): a Fable review found that it kept the hooks on the secure desktop. A media key at the lock screen then fails SendInput and latches RecoveryRequired. A user switch from the lock screen strands the hooks, because the guardian's clear needs console admission. The input-desktop name check alone (OpenInputDesktop == "Default") is true in a disconnected session, so it is used only alongside a session check (THX).

## Watch out
Delivery tracking is off while nothing has focus (CanObserve(0) is false), so a lost driver output goes undetected until a window has focus. Console loss straight from an unlocked, unfocused desktop (RDP takeover) now happens with hooks set. Base had the same stranding whenever a window had focus. Lock, UAC and user-switch behavior is code-reviewed only, not tested attended.
