---
title: "Native custody admission: contention is retried, not fenced"
author: Jack
date: 2026-11-28
branch: refactor/native-custody-release-split
touches:
  - src/OpenBlade.NativeCustody/NativeCustodyAdmission.cs
---

## Decided
- NativeCustodyAdmission (src/OpenBlade.NativeCustody/NativeCustodyAdmission.cs) classifies admission failures. Win32 32/33 anywhere in the chain (also inside NativeRecoveryException from owner\writer.lock) is contention: six attempts over about 6 s, then NativeCustodyContentionException, an ordinary startup failure that SCM's restart actions retry.
- Trust refusal, IOException, InvalidDataException and UnauthorizedAccessException fence through NativeCustodyFenceException; the Service catches only that type. Other types are rethrown unchanged.
- Access denied (5) fences: custody locks are opened existing and never deleted, so a delete-pending open is not expected and cannot be told apart from a DACL refusal.

## Tried and ruled out
- A blanket IOException fence in the Service: the previous Service holds exclusion.lock until DI disposal, after STOPPED, so Restart-Service fenced the new process permanently.

## Watch out
- ManagedMailboxStartup.Open itself still treats contention as a refusal; only Admit retries. Tests that call Open directly with a held lock expect a refusal.
- After switching between a cargo-built native DLL and the prebuilt payload, stale openblade_ffi.dll copies in bin dirs fail ProductNativeRuntime.VerifyHash (category 109) because copy-if-newer skips them; delete the mismatched copies and rebuild.
