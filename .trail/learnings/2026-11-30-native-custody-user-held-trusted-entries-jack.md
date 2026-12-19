---
title: "Native custody: user-held trusted entries (#1022)"
author: Jack
date: 2026-11-30
branch: fix/native-custody-user-held-entries
touches:
  - docs/windows-native-origin-status.md
---

## Decided
- Only a lease's innermost in-scope directory takes part in share accounting (LIST_DIRECTORY | READ_CONTROL, sharing read/write, denying delete). Every ancestor, and install's unscoped ProgramData lease (WindowsNativeEpochFiles.PinUnscoped), is opened with READ_CONTROL | READ_ATTRIBUTES | SYNCHRONIZE (AttributeAccess), which NTFS neither checks nor records for sharing. A standard user who lists C:\, ProgramData or a Users-readable ancestor with FILE_SHARE_NONE can no longer make a pin fail.
- Rename protection is not weakened by that. Measured on NTFS: renaming a directory (MoveFileEx and POSIX FileRenameInfoEx) fails with ERROR_ACCESS_DENIED while any handle below it is open, even an attribute-only one; an attribute-only handle on the directory itself does not stop it; the old self pin made the rename open fail with 32. So the innermost pin protects every ancestor. Install's ProgramData lease has no handle below it at first, so install re-runs RequireSharedAncestor under the native root pin (VerifySharedAncestors).
- Admission locks (root writer.lock, owner\writer.lock) are created with the same private recipe as exclusion.lock (PrivateFileSecurity: protected, SYSTEM + Administrators full control). Setup's opens (OpenProductForSetup, used by OpenProductAsync and CreateOrOpenProductForInstall) move a legacy writer.lock in place: one DACL write through an AttributeAccess | WRITE_DAC handle, owner kept. ClassifyAdmissionLock accepts only the exact inherited public-root descriptor (SY FA, BA FA, BU 0x1200a9, all ID, unprotected, owner SY or BA); anything else refuses and is preserved. No journal: one atomic write, idempotent, and every build (C# RequireProtectedEntry, Rust Policy::Record) admits both descriptors.
- The Service's admission never rewrites a DACL, and still accepts a legacy public writer.lock (no new fence on un-migrated stores); its contention stays trusted contention.

## Tried and ruled out
- A pin shape that both resists a share-none holder and denies delete sharing: impossible. Any open that requests read, write, append, execute or delete conflicts with a FILE_SHARE_NONE holder, and only such an open records a share mode.
- Making the public native tree private: the native Session Agent runs as the signed-in user and reads root.bin, current.bin, the selection frontier, epoch records, package.exe and app\ (native_package.rs read_package), so Users must keep read. Making a blocked public record read non-fatal would admit custody on unchecked evidence. Both rejected; the residual is documented in docs/windows-native-origin-status.md.
- Falling back to an attribute-only leaf pin on contention for Users-readable directories: it relaxes the leaf's rename block against trusted principals and buys nothing while root.bin and the other public records remain holdable.

## Watch out
- A user can still delay admission by holding the public native root directory or a Users-readable record under it (share-none or a byte-range lock), only on PCs with a native store. Closing that needs the native Session Agent to stop reading Users-readable store files.
- A user's handle opened before Setup moved writer.lock keeps its access until it is closed.
- The Rust native host has the same ancestor pattern: windows_protected_path.rs pin_root opens the drive and every ancestor with read access sharing read/write. Not changed here.
- You cannot hold a live fixture's own root share-none in a test: its retained pin already has list access. Hold a subdirectory, or nest a supplied fixture (CreateSuppliedPrivateFixture) under a directory you can hold.
