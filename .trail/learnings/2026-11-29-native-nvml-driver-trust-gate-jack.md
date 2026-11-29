---
title: Native NVML driver-trust gate
author: Jack
date: 2026-11-29
branch: feat/native-nvml-trust
touches:
  - docs/windows-native-thermal-mutation.md
  - docs/windows-rust-development-service.md
  - tools/openblade-windows-host/Cargo.toml
  - tools/openblade-windows-host/src/driver_trust.rs
  - tools/openblade-windows-host/src/driver_trust/tests.rs
  - tools/openblade-windows-host/src/driver_trust/windows.rs
  - tools/openblade-windows-host/src/installed_main.rs
  - tools/openblade-windows-host/src/windows/scm/installed/gpu_clock_offsets.rs
  - tools/openblade-windows-host/src/windows/scm/installed/nvml_library.rs
  - tools/openblade-windows-host/src/windows/scm/installed/nvml_library_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/nvml_library_windows.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_mutation.rs
---

## Decided
- The NVML gate lives in `installed/nvml_library.rs` (`Gate`, `Machine` seam, tests in `nvml_library_tests.rs`, Windows calls in `nvml_library_windows.rs`). Both NVML callers get it through the unchanged `nvml_library::load(resolve)`.
- Binding: `nvlddmkm` service (Type 1) -> ImagePath `nvlddmkm.sys` directly in one `DriverStore\FileRepository\<pkg>` directory -> the one `.cat` there -> `verify_catalog_members(cat, [System32\nvml.dll], [Microsoft WHCP])`. `package::capture` does not fit: DCH image is not in `System32\drivers`, System32 `nvml.dll` is the package's renamed `nvml_loader.dll` (INF line `nvml.dll,nvml_loader.dll,,0x00004000`), and `nvrzi.inf` is ~2 MB, over the INF contract's 1 Mi-unit bound.
- Signer: embedded Authenticode under NVIDIA via `driver_trust::matches_publisher_identity` (CN/O/L/S/C exact, any `OU` ignored). This host's 621.24 subject is `CN=NVIDIA Corporation, OU=1004yx4, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US`; an exact subject would break at the next certificate renewal.
- Stability: `driver_trust::windows::hold_authenticode_file` returns a `HeldFile` (read access, FILE_SHARE_READ only, as managed's THX `OpenVerifiedRead`); the loader maps the full path while it is held, then `GetModuleFileNameW` must equal the held path or the module is freed. It replaced the unused `verify_authenticode_file`; `verify_object` now returns the signer subject instead of matching inside.
- Cost: a refusal of an unchanged library + service image (size/created/written stamps) is reused for `TRUST_LIFETIME` (60 s), verification outside the lock. Admitted loads are not cached.
- Diagnostics: `nvml_library::record_refusals` is wired from `thermal_mutation::native_parts` into the export history (`OpenBlade.DiagnosticTrace`, once per change). Live readings without the thermal runtime have no history.
- `service-gpu-clock-tuning-v1` now implies `driver-api-trust`; `nvml_library` and `gpu_clock_offsets::windows`/`production` compile only with live readings or clock tuning. Packaged feature sets do not change.

## Tried and ruled out
- `pdh.dll`/`dxgi.dll`: import-table Windows components loaded at process start, not through a LoadLibrary site; the gate does not apply. Left with the package import-allowlist review.
- Package readers' GPU clock-tuning refusal stays: the gate was one of two named conditions; the packaging stage, profile triggers and `setGpuClockTuning` still block.

## Watch out
- The System32 `nvml.dll` is NVIDIA's loader; it loads the DriverStore implementation itself, unchecked by OpenBlade.
- `signtool verify /pa` and `/c NV_DISP.CAT` accept this host's `nvml.dll`, but the Rust gate has never run against a real driver (tests use the seam only).
- Mutants killed: signer accept-all, hold released before load, module-path check removed, fallback load on refusal.
