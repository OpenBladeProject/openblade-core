---
title: "Display mode readout retries, budget and per-model queries"
author: Jack
date: 2026-12-22
branch: feat/display-mode-readouts
touches:
  - docs/developer-guide.md
  - evidence/source-reviewed-blades/2026-12-22-gpu-and-panel-mode-readouts.json
  - src/OpenBlade.Contracts/DeviceState.cs
  - src/OpenBlade.Protocol/DisplayModeProtocol.cs
  - src/OpenBlade.Protocol/ExperimentalBladeFactory.DisplayModes.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.DisplayModes.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.LocalDimming.cs
  - src/OpenBlade.Protocol/FirmwareQueryDiagnostics.cs
  - src/OpenBlade.Protocol/IBladeDevice.cs
  - src/OpenBlade.Service/ServiceControlRuntime.DisplayModes.cs
---

## Decided
- This replaces the retry and budget rules in the first GPU mode and panel mode learning of the same day.
- 0D/8A goes only to RZ09-0330, RZ09-0421, RZ09-0423, RZ09-0427 and RZ09-0529. On the series 9 and 10 products Synapse takes a fixed value and never calls that getter.
- 0D/8B is not sent at all. It only decides whether Synapse offers its own mode switch.
- One attempt is canceled after two seconds, exchange included. The HID session treats that cancellation like its own exchange timeout: it ends the session and keeps the shared gate until the native request has finished.
- Up to three attempts in separate observations. Known values stay until the last attempt fails, then they become unknown. An attempt interrupted by low power or shutdown does not count.

## Tried and ruled out
- A budget checked only between queries. A query started just before it ended could still take its full three seconds.
- Canceling a running exchange when low power or shutdown begins. That would end a healthy session right before the cleanup writes, so the check runs only between queries.

## Watch out
- A codec read test that starts from JsonSerializer output is rejected for its property names, so it proves nothing. Start from a frame that the codec wrote and first show that it is accepted unmodified.
