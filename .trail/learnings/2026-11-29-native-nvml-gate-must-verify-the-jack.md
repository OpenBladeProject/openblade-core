---
title: "native NVML gate must verify the package implementation, not the System32 stub"
author: Jack
date: 2026-11-29
branch: feat/native-nvml-trust
touches:
  - docs/windows-native-thermal-mutation.md
  - docs/windows-rust-development-service.md
  - src/OpenBlade.NativeCustody/NativeArtifact.cs
  - tools/openblade-windows-host/Cargo.toml
  - tools/openblade-windows-host/src/diagnostic_export/history.rs
  - tools/openblade-windows-host/src/diagnostic_export/host.rs
  - tools/openblade-windows-host/src/driver_trust.rs
  - tools/openblade-windows-host/src/driver_trust/tests.rs
  - tools/openblade-windows-host/src/driver_trust/windows.rs
  - tools/openblade-windows-host/src/native_package.rs
---

## Decided
- `%windir%\System32\nvml.dll` is NVIDIA's loader stub (the package's `nvml_loader.dll`, hard-linked). Its `nvmlInit_v2` loads `<package>\nvml.dll` by path and forwards every export there. A trust gate that verifies the System32 file admits none of the code that runs, so the native gate (`nvml_library.rs`) never opens or loads the stub: it admits and loads `<package>\nvml.dll` (the module nvidia-smi loads) and resolves the exports from it.
- The package comes from the `nvlddmkm` ImagePath. Every display adapter with vendor 10DE must report the same package as its D3DKMT `DRIVERSTOREPATH` (this host reports `\SystemRoot\System32\DriverStore\FileRepository\<pkg>`); otherwise the gate refuses with `PackageMismatch`. With no NVIDIA adapter the ImagePath stands, as in the stub.
- `NVML_LOADER_ALT_PATH` is deliberately ignored. The stub passes it verbatim to `LoadLibraryA`. This, the mismatch refusal and never needing the System32 copy are declared differences from managed's DllImport.
- Catalog membership hashes the held handle itself (`verify_held_catalog_member`), not a second handle opened by path, and computes no content identity.
- The publisher decision lives in the gate (`hold_signed_file` returns the signer subject), so the scripted tests cover it.
- A module already mapped from the path is reused only if this gate admitted it (`GetModuleHandleExW` with UNCHANGED_REFCOUNT, checked while the file is held). The post-load `GetModuleFileNameW` check can only detect, because `DllMain` has already run.
- A resolve failure is cached per caller under the same stamp key for the refusal lifetime, so a driver without the clock-offset exports does not block temperature, and does not rerun WinVerifyTrust on every init.

## Tried and ruled out
- Verifying System32\nvml.dll and trusting the stub to load the right implementation: refuted in review, since the implementation is NVIDIA code that the gate never checked.

## Watch out
- In a live-readings build without the thermal runtime, the only history producer is the gate's own `nvml_library::history()`, which `StatusSource::diagnostics` returns. A build without the export records nothing.
- `D3DKMTEnumAdapters2` with a null array returned 34 on this host for 3 adapters. Allocate that many, then truncate to the second call's count, and close every returned handle.
- Git Bash `sed -i` on a CRLF doc can silently rewrite it as LF. Edit CRLF files through PowerShell ReadAllText/WriteAllText and recount CRLF afterwards.
