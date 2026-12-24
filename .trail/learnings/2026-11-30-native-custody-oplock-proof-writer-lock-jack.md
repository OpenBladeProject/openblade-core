---
title: "Native custody: oplock-proof writer.lock migration (#1022 review)"
author: Jack
date: 2026-11-30
branch: fix/native-custody-user-held-entries
touches:
  - docs/windows-native-origin-status.md
  - src/OpenBlade.NativeCustody/WindowsNativeEpochFiles.cs
  - tests/OpenBlade.Deployment.Tests/NativeCustodyAdmissionLockTests.cs
  - tests/OpenBlade.Deployment.Tests/NativeCustodyUserHeldEntryTests.cs
---

## Decided
- Attribute-only access (READ_CONTROL | READ_ATTRIBUTES | SYNCHRONIZE, plus WRITE_DAC) escapes share accounting but not oplocks: READ_CONTROL and WRITE_DAC break a batch oplock, and CreateFileW waits for the holder to acknowledge. A standard user can take a batch oplock on a Users-readable file and never acknowledge, so the open waits forever. Setup's writer.lock migration (ProtectLegacyWriterLock) therefore opens through NtCreateFile with FILE_COMPLETE_IF_OPLOCKED (OpenChecked's completeIfOplocked, via the CreateFile helper). It returns at once (STATUS_OPLOCK_BREAK_IN_PROGRESS, 0x108) and Get/SetSecurityInfo on that handle do not wait. OpenChecked refuses completeIfOplocked on an open that is not attribute-only, because skipping the break on a share-checked open could fail a share check that waiting would have passed.
- The Setup wiring is testable on a fixture: WindowsNativeEpochFiles.OpenProduct(files, protectLegacyWriterLock) and CompleteInstallOpen(files) take an already pinned store (and own it). RequirePublicRoot skips the product public-root recipe for a fixture, whose root recipe VerifyAccess checks.
- VerifySharedAncestors compares each held ancestor's final path with its expected path before it checks any descriptor; under the root pin that proves the attribute-only ancestor handles are the root's real ancestors.

## Tried and ruled out
- Treating the attribute-only migration open as unstoppable by a user who holds the lock: true for share modes, false for an unacknowledged batch oplock (the reviewer's probe stalled it).
- Fixing the oplock exposure for records and the public root here: admission's reads need data access, and FILE_COMPLETE_IF_OPLOCKED on a share-checked open changes its sharing outcome. Left documented.

## Watch out
- An oplock on the public root or a Users-readable record turns admission's "retry and then fail" into an unbounded wait. The Service's AcquireWriter waits the same way on a writer.lock that Setup has not yet made private, or on one a user opened (with an oplock) before the move; that handle keeps its access until it closes.
- A test that holds a batch oplock (FSCTL_REQUEST_BATCH_OPLOCK on an overlapped handle) must close the holder before awaiting the code under test, and free the OVERLAPPED only after the request completes.
- The native Rust Service's pin_root still share-accounts every ancestor; it is tracked as its own stage.
- Removing completeIfOplocked, or zeroing FILE_COMPLETE_IF_OPLOCKED (0x100), makes the oplock test wait its full 10 s and then fail; a whole-suite run with such a mutant is slow, not hung.
