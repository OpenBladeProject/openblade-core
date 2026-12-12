---
title: "S11 special keys: derive at publication, not per status (supersedes the sync_special_keys note)"
author: Jack
date: 2026-12-11
branch: feat/native-special-key-capability
touches:
  - docs/windows-native-service-special-keys.md
  - docs/windows-rust-development-service.md
  - tools/openblade-windows-host/Cargo.toml
  - tools/openblade-windows-host/src/service_status.rs
  - tools/openblade-windows-host/src/service_status/capability_record.rs
  - tools/openblade-windows-host/src/service_status/capability_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/driver_mode_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
---

Correction to the S11 Driver-mode note: the pair is not derived per status.
Subscription and getStatus statuses are built from a metadata base that never read the device (deviceVerified false, mode null), so per-status sync publishes the pair only in a read reply.
It is derived in ReadSource::project_beside_thermal from driver_mode_confirmed() (read admission and 15 s) plus confirmedState.is_some(), via Snapshot::with_special_keys. Every status passes through it; never read the status's own deviceVerified or keyboardDriverModeActive.
Known, not fixed: native subscription statuses carry deviceVerified false, so neither Agent admits a key from them.
