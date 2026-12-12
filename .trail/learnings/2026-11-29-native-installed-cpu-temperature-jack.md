---
title: Native installed CPU temperature
author: Jack
date: 2026-11-29
branch: feat/native-cpu-temperature
touches:
  - ".github/workflows/rust.yml"
  - docs/windows-rust-development-service.md
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.NativeLiveReadingVectors.cs
  - tools/openblade-windows-host/Cargo.toml
  - tools/openblade-windows-host/src/cpu_worker.rs
  - tools/openblade-windows-host/src/cpu_worker/windows.rs
  - tools/openblade-windows-host/src/cpu_worker/windows/native.rs
  - tools/openblade-windows-host/src/cpu_worker/windows/tests.rs
  - tools/openblade-windows-host/src/service_status.rs
  - tools/openblade-windows-host/src/windows/scm/installed/gpu_temperature.rs
---

## Decided
- Native installed CPU temperature lives behind `service-live-readings-v1` (now implies `driver-api-trust`), beside the GPU read: `installed/cpu_temperature.rs` runs the unchanged `cpu_worker::Supervisor` on its own tokio task over `cpu_worker::windows::InstalledLauncher` (`%ProgramFiles%\OpenBlade\OpenBlade.CpuTemperature.exe --worker`). No new capability marker: the live-readings image is already refused by name by both package readers.
- PawnIO admission is ported to Rust (`installed/pawnio.rs`, Windows reads in `pawnio_windows.rs`) and runs before every launch on the launch's blocking thread. Managed only checks inside the helper; the helper still checks too, so this is a duplicate gate, not a replacement. A refusal is `Stage::Admission`, launches nothing and counts as a failed start (back-off).
- A started sample is NOT cancelled when its observation stops waiting (250 ms after its reading). Managed poisons on caller cancel; native keeps the helper and drops the late value. Stop does drop the sample, which poisons and closes the job without waiting.
- The installed helper inherits the Service environment (managed Process.Start parity); the fixture keeps an empty block. The launch path strips the `\?\` drive prefix (`native::plain`).

## Tried and ruled out
- Waiting on a semaphore like managed: one running + one queued request, any further one gets null, as the GPU reader does.
- Building a fan-curve/Fan Stop consumer: native has neither loop (ManualCurve is refused), so the CPU value feeds only liveReadings.

## Watch out
- `Pending::temperature` (gpu_temperature.rs) also filters the codec bound 0..=115 for CPU; a >115 C reading publishes null, never refuses the reply.
- `driver_trust::windows` is `#[cfg(not(test))]`, so `pawnio_windows::Windows::verify_catalog` returns Unsupported in tests; tests use the fake `Machine`.
- The live-readings-alone clippy lane has pre-existing dead-code errors; CI lints live readings only beside profiles/fans/export/lighting.
- The Bash tool collapsed `\?\` to `\?\` inside a quoted heredoc; write Windows path literals with Write/Edit.
- `live-reading-native-frames.json` now carries `cpuTemperatureCelsius`; regenerate with OPENBLADE_REGENERATE_NATIVE_LIVE_READING_FRAMES and the C# frame test asserts it.
