---
title: "Native unclean ends round 2: empty stages, private attempts, Setup rehearsal"
author: Jack
date: 2026-12-23
branch: fix/native-unclean-end-recovery
touches:
  - tools/openblade-windows-host/src/windows/scm/installed/owner_retirement_tests.rs
---

## Decided
- Setup hands back `thermal-mutation.journal.pending` whatever it holds, also with zero bytes: it only says that a row was being published, and only its digest is kept. The journal itself with zero bytes is damage and is refused. Every other stage is skipped by name.
- New epochs get a private `attempts` folder in the call that creates it. Old epochs keep the listable one and load as before; there is no migration, because the exposure ends with the epoch.
- `SetupCommandRunnerTests.UncleanEnds.cs` runs every cut and refused end of `native-unclean-ends-v1.json` through the real runner and platform. `WindowsSetupPlatform.NativeReadiness` is the seam for the started Service.

## Tried and ruled out
- All four commands over every end: 12 minutes on a loaded PC. A managed install retires as a repair does and a purge as an uninstall, so only the journal cuts run all four.

## Watch out
- Setup.Tests needs `-p:OpenBladeNativePackageTests=true` on restore, build and test, or this file is compiled out.
- The attempts folder tests are in the partial class `ManagedMailboxCorrectionTests`, so a filter on their file name runs nothing.
- An access test for another user needs an open with exactly FILE_READ_ATTRIBUTES (`NtOpenFile`): `CreateFileW` always adds SYNCHRONIZE.
