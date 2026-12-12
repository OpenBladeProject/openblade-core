---
title: Native CPU temperature corrections
author: Jack
date: 2026-11-29
branch: feat/native-cpu-temperature
touches:
  - tools/openblade-windows-host/src/cpu_worker/windows.rs
  - tools/openblade-windows-host/src/cpu_worker/windows/native.rs
  - tools/openblade-windows-host/src/cpu_worker/windows/tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/cpu_temperature.rs
  - tools/openblade-windows-host/src/windows/scm/installed/cpu_temperature_fake.rs
  - tools/openblade-windows-host/src/windows/scm/installed/cpu_temperature_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/pawnio.rs
  - tools/openblade-windows-host/src/windows/scm/installed/pawnio_windows.rs
  - tools/openblade-windows-host/src/windows/scm/installed/pawnio_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/mailbox_read.rs
  - ".github/workflows/rust.yml"
---

Corrects and extends the 2026-11-29 "Native installed CPU temperature" learning, whose text lost a backslash (it reads `\?\` where it means the verbatim prefix `\\?\`) and whose touches list missed the new reader files.

## Decided
- The launch path strips the verbatim drive prefix `\\?\` that `fs::canonicalize` adds (`cpu_worker/windows/native.rs` `plain`); a verbatim UNC or volume path is kept.
- Helper exit is observed from a one-shot `RegisterWaitForSingleObject` (WT_EXECUTEONLYONCE) on the process handle feeding a tokio oneshot, unregistered with `UnregisterWaitEx(INVALID_HANDLE_VALUE)` before the handle closes (`ExitWait`, declared before `process` in `Process`). Nothing wakes while the helper runs. A failed check, or a wait that cannot be registered, retries after 10 ms doubling to 1 s.
- The private pipes carry the protected DACL `D:P(A;;GA;;;SY)(A;;GA;;;OW)` instead of the default, which gave Everyone read access; first-instance and the client PID check stay.
- `%ProgramFiles%\OpenBlade` is resolved for each launch (`Directory::Installed`), so a failure is a recorded, retried launch fault instead of a reader that stays absent for the Service's life. `Host::admitted_by` is the seam that proves the installed reader is given the real PawnIO admission.
- REG_SZ values drop only the one trailing terminator, as .NET does, so `PawnIO\0junk` is not read as `PawnIO`.

## Watch out
- The Bash tool collapses `\\` to `\` in heredocs and in perl/sed replacement text; a perl `\\0` replacement wrote raw NUL bytes into a Rust file. Write path literals and escapes with Write/Edit, or put perl code in a script file.
- `tokio::select!` with `if` preconditions panics when every branch is disabled; `run_generation` keeps a timed branch whenever there is no signal.
