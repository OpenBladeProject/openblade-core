---
title: S11 special-key capability follows confirmed Driver mode (supersedes earlier S11 note)
author: Jack
date: 2026-12-11
branch: feat/native-special-key-capability
touches:
  - ".github/workflows/rust.yml"
  - docs/windows-native-agent-special-keys.md
  - docs/windows-native-service-special-keys.md
  - docs/windows-rust-development-service.md
  - rust/README.md
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.NativeCapabilityRecordVectors.cs
  - tools/openblade-windows-host/Cargo.toml
  - tools/openblade-windows-host/src/service_status.rs
  - tools/openblade-windows-host/src/service_status/capability_record.rs
  - tools/openblade-windows-host/src/service_status/capability_tests.rs
---

Supersedes the S11 note that the special-key capability follows the lighting composition alone.
Native publishes specialKeyBindingsAccess ReadWrite and 31 slots only while the Service-confirmed keyboard Driver mode is true on a verified confirmed state (Snapshot::sync_special_keys), because managed returns ReadWrite only from an open ProductionLightingPort, which exists only after EnsureDriverModeAsync reads Driver mode back.
service-special-key-bindings-v1 therefore implies keyboard-driver-mode, performance-shortcut, one-shot-laptop-controls and live-readings. The compiled baseline record keeps null and 0; capability_record::set_special_keys is the only publisher. Any code that sets the confirmed state or keyboardDriverModeActive must call sync_special_keys.
msys sed -i strips CR from CRLF files; re-add CR afterwards.
