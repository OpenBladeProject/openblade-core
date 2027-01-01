---
title: "Port GPU Valet's fixes to GPU parking"
author: Jack
date: 2027-01-01
branch: feat/gpu-park
cost: { minutes: 29, tokens: 273351 }
touches:
  - src/OpenBlade.GpuPark/GpuParkLock.cs
  - src/OpenBlade.GpuPark/GpuParkOperation.cs
  - tests/OpenBlade.GpuPark.Tests/GpuParkOperationTests.cs
  - tests/OpenBlade.GpuPark.Tests/GpuParkPartsTests.cs
  - tests/OpenBlade.GpuPark.Tests/ParkedDriverTests.cs
  - AGENTS.md
  - docs/gpu-park.md
  - src/OpenBlade.GpuPark/OtherGpuTools.cs
  - src/OpenBlade.GpuPark/Program.cs
  - src/OpenBlade.GpuPark/WindowsGpuParkPlatform.cs
---

## Decided
- The certificate is trusted only during the driver change. The dummy-device test restarts the parked driver without it, and it still loads.
- Two helpers are kept apart by a file in an admin-only subfolder of the install folder. The locks of GPU Valet and BladeEco are named mutexes, trusted only if administrators own them; a restore goes on after one minute without an untrusted one.
- A non-GPU device that something else changed while parked counts as restored only on the first restore since a real Windows start, because an earlier try may have changed it itself.

## Tried and ruled out
- A named mutex for the helper itself: any program can create it first and keep the GPU off.
- An admin-only lock file directly in Program Files: whoever may list the folder can open the file for its attributes, and DeleteOnClose then stays pending.

## Watch out
- All lock waits share one clock. Task Scheduler ends the restore task after 30 minutes, also in the middle of a driver change.
- Any program can hold an INF open without sharing. Ask the driver store for its name then.
- Changing the driver's source needs two pushes: one for the workflow to build, one with the built package.
