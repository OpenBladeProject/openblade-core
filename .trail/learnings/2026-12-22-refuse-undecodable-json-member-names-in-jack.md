---
title: Refuse undecodable JSON member names in IPC messages
author: Jack
date: 2026-12-22
branch: fix/ipc-malformed-member-names
cost: { minutes: 14, tokens: 319865 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - src/OpenBlade.Contracts/IpcJsonValidation.cs
  - tests/OpenBlade.Contracts.Tests/IpcJsonValidationTests.cs
  - tests/OpenBlade.Service.Tests/NamedPipeControlServerTests.cs
  - tests/OpenBlade.SessionAgent.Tests/WindowsBatteryReportIpcTests.cs
---

## Decided

- PR #1101: `IpcJsonValidation` reports a member name that cannot be decoded as text as `JsonException`. The service codec and `SessionIpcFraming` already turn that into a refused message, so the fix sits in the shared validator, not in each server loop.
- The saved-settings readers in `OpenBlade.Service` have a similar gap (`BatteryConfigurationStore.RejectDuplicateMembers`, plus the `ContainsFutureSchema` and `HasSchemaVersion` peeks). Setup limits those files to SYSTEM and administrators, so this is a damaged-file recovery problem and a separate change.

## Tried and ruled out

- Other codecs: the audio, display and GPU session codecs skip this validator, and `JsonSerializer` already reports the same input as `JsonException`. The deployment broker already catches it.
- Throwaway fuzzing of the service and session request codecs after the fix found no other escaping exception type.
- The Rust branch `feat/rust-windows-backend` has no pipe server yet, only the status CLI client, which returns an error for any JSON failure.

## Watch out

- `Utf8JsonReader.GetString()`, `JsonProperty.Name`, `NameEquals` and `TryGetProperty` throw `InvalidOperationException`, not `JsonException`, for undecodable text. `JsonSerializer` converts it; hand-written reader code does not.
- Fixing only the duplicate check in the settings stores is not enough: their recovery path then calls the schema peeks, which catch only `JsonException`.
- In a pipe test, read the server's reply before awaiting the server task. The pipe has no buffer, so the server's write otherwise waits and times out after two seconds.
- `Build-NativeDevelopment.ps1` needs rustup's `cargo +version` form. With only a toolchain folder on disk, a small forwarding shim on PATH that drops the first argument makes the Service tests build.
