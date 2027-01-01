---
title: "Native custody staging outside listable record folders (#1041)"
author: Jack
date: 2026-12-09
branch: fix/native-custody-staging-fence
cost: { minutes: 30, tokens: 557216 }
touches:
  - docs/windows-native-origin-status.md
  - src/OpenBlade.NativeCustody/WindowsNativeEpochFiles.cs
  - tests/OpenBlade.Deployment.Tests/NativeCustodyOplockTests.cs
  - tests/OpenBlade.Deployment.Tests/NativeCustodyPublicationTests.cs
  - tests/OpenBlade.Deployment.Tests/NativeCustodyStagingTests.cs
  - tests/OpenBlade.Setup.Tests/MachineDataDirectorySecurityTests.cs
---

## Decided
- Publish on the product native store stages receipts in %ProgramData%\OpenBlade\NativeStaging (inside Setup's protected machine-data folder, outside the native root); fixtures stage in "<root>.staging". The staged file is renamed by handle into the public folder.
- Before the rename, Publish writes the destination folder's inheritable DACL onto the staged handle with NtSetSecurityObject (stores INHERITED ACEs as given; SetSecurityInfo/MARTA would recompute from the staging parent) and reads it back. The DACL write is bounded by WithinPublicationWait because it breaks and waits on oplocks like a rename.
- First install creates %ProgramData%\OpenBlade with the private recipe when absent, because root.bin is published before ProtectMachineDataAsync runs.
- writer.lock and attempts\custody.lock stay where they are; they are oplock-holdable via attribute-only opens (documented in docs/windows-native-origin-status.md), revisit at cutover (#1014).

## Tried and ruled out
- Staging as a ProgramData sibling: users can pre-create (squat) folders in ProgramData.
- Staging inside the native root: older builds' exact-entry checks fence on any unknown name.
- Auto-deleting stale receipt-*.tmp files: the "preserve unknown evidence" fence is deliberate and needs an owner decision.

## Watch out
- List access on a folder grants FILE_READ_ATTRIBUTES on every child regardless of the child's DACL, and that handle can take an oplock. "Private DACL" alone does not make a file unholdable.
- Reading a file descriptor with AccessControlSections.All needs SeSecurityPrivilege; compare Owner|Group|Access instead.
- Setup.Tests/Service.Tests/full solution need rustc (OpenBlade.Core.Native); Deployment.Tests builds without it.
