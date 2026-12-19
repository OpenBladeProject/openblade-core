---
title: "Optional custody storage: contention is retried, absence stays optional"
author: Jack
date: 2026-11-29
branch: fix/native-custody-optional-contention
touches:
  - src/OpenBlade.NativeCustody/WindowsManagedMailboxHandoff.cs
  - src/OpenBlade.NativeCustody/ManagedMailboxStartup.cs
  - src/OpenBlade.NativeCustody/NativeCustodyAdmission.cs
  - src/OpenBlade.NativeCustody/WindowsNativeEpochFiles.cs
---

## Decided
- Optional mailbox storage (WindowsManagedMailboxRun.OpenOptionalStorage) and the legacy exclusion share one filter, IsUnavailableStorage: IOException, UnauthorizedAccessException, InvalidDataException and Win32 2/3/5 are absent storage, except anything NativeCustodyAdmission.IsContention matches (32/33 at any depth). Contention propagates to Admit and is retried like any custody lock.
- ManagedMailboxStartup.Open's optional-enrollment filter excludes the same contention, so a held enrollment store is retried instead of starting the run unenrolled.
- OpenOptionalStorage and AcquireUnenrolledExclusion take an optional ManagedMailboxStorage (OpenManaged), like AcquireLegacyExclusion, so tests drive the real opens.
- Contention that outlasts the retry is not a fence: one critical entry, then a startup failure SCM restarts. Only fences stop with SERVICE_STOPPED exit 0.
- A sharing violation is only contention for an entry its scope trusts. WindowsNativeEpochFiles.OpenChecked, on 32/33 with a scope, reopens with READ_CONTROL only (no share mode denies it) and runs the same VerifyAccess; untrusted or unreadable refuses as UnauthorizedAccessException with no Win32 32 in the chain. Otherwise any user could squat %ProgramData%\OpenBlade.ManagedHandoff, hold it open, and keep the release Service from starting. Untrusted required custody now fences while held, as it does unheld.
- Setup epoch Begin and LocalDev AcquireManagedEnrollmentChangeCustody take the legacy exclusion without Admit's retry and fail closed on contention; wrapping them in Admit would change the exception types their callers handle.

## Tried and ruled out
- `when (false)` as a mutant: CS8360 breaks the build under TreatWarningsAsErrors; use a non-constant always-false filter instead.
- Trusting presence plus a sharing violation (review of d77501de): the pin fails before its trust check, so the holder chose the classification.

## Watch out
- To hold a directory as contention in a test, open it with DELETE access and share-all (FILE_FLAG_BACKUP_SEMANTICS); pins open directories sharing read/write but not delete, so they fail with Win32 32. Release the fixture's own pin first, or the hold itself fails.
- The managed optional store is held by its anchor's writer.lock, which CreateOrOpenManagedHandoffChild takes before creating anything.
- Service.Tests fixture tests are under OPENBLADE_NATIVE_PACKAGE_TESTS and only build with -p:OpenBladeNativePackageTests=true; the default solution test run skips them.
