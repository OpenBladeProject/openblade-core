---
title: Native Service device verification parity (S12)
author: Jack
date: 2026-12-11
branch: feat/rust-windows-backend
cost: { minutes: 23, tokens: 23859 }
touches:
  - captures/
  - docs/windows-native-service-special-keys.md
  - docs/windows-rust-development-service.md
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.NativeLiveReadingVectors.cs
  - tools/openblade-windows-host/src/windows/scm/installed/device_verification.rs
  - tools/openblade-windows-host/src/windows/scm/installed/device_verification_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - tools/openblade-windows-host/src/windows/scm/installed/status_source.rs
  - tools/openblade-windows-host/src/windows/scm/installed/status_source_tests.rs
  - docs/windows-native-lighting.md
---

## Decided
- Managed has no steady-state observation: ServicePeriodicObservationLoop only observes for convergence or pending transitions, so DeviceVerified is sticky. ObservationFailureThreshold=3 counts device-probe misses; read failures on a present device publish Unavailable with DeviceVerified true.
- Native matches with sticky verification by read admission plus the metadata HID enumeration as the presence probe (3 consecutive non-Candidate outcomes withdraw; stalled refreshes are not probes). One read is owed per new admission; while unverified with the device found, retry at most every 15 s (managed MaintainDriverModeAsync cadence).
- Capability identity and the special-key pair follow verification, not the 5 s confirmedState retention.
## Tried and ruled out
- A 5 s retention window: with the tray closed nothing reads, so special keys lapsed.
- A steady 15 s 0D/82 read: hardware traffic managed does not make.
## Watch out
- Native has no device-removal notification and the ReadLease generation is fixed per process; only the lifecycle epoch changes the admission. The enumeration probe is the only removal signal.
- Every write still takes its own fresh exact-device admission; sticky verification never admits a write.
