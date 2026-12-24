---
title: "Held-entry probe: reparse flag, custody flags and handle are each pinned"
author: Jack
date: 2026-11-29
branch: fix/native-custody-optional-contention
touches:
  - src/OpenBlade.NativeCustody/WindowsNativeEpochFiles.cs
  - tests/OpenBlade.Deployment.Tests/NativeCustodyAdmissionTests.cs
---

## Decided
- The held-entry probe in WindowsNativeEpochFiles.RequireTrustedWhileHeld has three load-bearing details, each pinned by a test: OPEN_REPARSE_POINT (HeldJunctionSquatStaysOptional, a user junction to C:\Windows, which passes RequireProtectedEntry), the open's own privateCustody/legacyCustody flags (HeldPublicExclusionLockFencesOnFirstAttempt, HeldLegacyCleanupLockIsContentionOnlyForTheLegacyCleanupOpen), and `using` on the probe (NativeCustodyProbeHandleTests).
- The probe does not repeat OpenChecked's shape checks (final path, reparse attribute, link count). With them, a probe that followed a junction would fail on the final path anyway, which would make the OPEN_REPARSE_POINT mutant equivalent; the probe's only job is the entry's own owner and DACL.
- The retried Win32 codes live only in NativeCustodyAdmission.SharingViolation/LockViolation; OpenChecked uses them for the probe trigger.

## Tried and ruled out
- Deleting CreatePrivateFixture roots on Dispose. The DACL is not the obstacle (the token user owns them with FullControl; NativeEpochReopenTests deletes one recursively). Lifetime is: tests dispose a fixture to release its pin and keep using RetainFixtureView/ReopenLater views of the same root (about 200 call sites), so dispose-time deletion either fails on a pinned tree or removes one still in use.

## Watch out
- Process.HandleCount is process-wide: the probe-handle test sits in a DisableParallelization collection and counts inside GC.TryStartNoGCRegion, so neither parallel tests nor finalizers move the count.
- Every test hold (HoldDirectory, HoldFile) asserts that a pin-shaped open gets Win32 32 first; a hold that does not conflict would let a probe test pass without probing.
- Git Bash sed -i rewrites CRLF files as LF; re-add CR (sed 's/\r$//; s/$/\r/') and recount with tr before committing.
