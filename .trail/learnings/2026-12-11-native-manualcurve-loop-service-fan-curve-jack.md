---
title: Native ManualCurve loop (service-fan-curve-v1)
author: Jack
date: 2026-12-11
branch: feat/native-fan-curve
touches:
  - ".github/workflows/rust.yml"
  - docs/windows-native-thermal-mutation.md
  - docs/windows-rust-native-fans.md
  - rust/crates/openblade-domain/src/fan_history.rs
  - rust/crates/openblade-domain/src/fan_recipe.rs
  - rust/crates/openblade-domain/src/thermal_history.rs
  - rust/crates/openblade-protocol/src/fan.rs
  - src/OpenBlade.NativeCustody/NativeArtifact.cs
  - src/OpenBlade.NativeCustody/WindowsNativeFanHistory.cs
  - src/OpenBlade.NativeCustody/WindowsNativeHandback.cs
---

## Decided
- The native ManualCurve loop (`service-fan-curve-v1`, `fan_curve_loop.rs`) steps only a v4 curve owner's manual fans; each step is an ordinary `apply_fan_locked` reconciliation with its own `thermal_drift::Scope` guard, and targets are recomputed in the permit from freshly resolved saved settings.
- Per-channel targets are `FanPair::targets([u16; 2])` (same 0D/01 command); only v4 (`service-fan-curve-v1/rz09-0581-fan-linked-v4`) records carry `targets`; Fixed and Maximum keep equal targets.
- Owned Stop cleanup ignores a closed step scope (`FanPermit::authorize` checks the transition only when `!cleanup()`); otherwise Stop could never hand back an owner a convergence or curve step made.
- This supersedes the 2026-12-10 note that a native curve loop cannot journal under the fan history (v4 records intent mode 2 and per-channel targets) and the 2026-11-29 note that native has no curve loop.
## Tried and ruled out
- Removing the loop-level competing-controller, HyperBoost, halt, same-owner or applied-status checks leaves the curve tests green: per-write admission, `confirmed_manual_fans`, the store fence and the permit's saved-intent check refuse the same writes. They stay as cheap early exits; do not count them as the only gate.
- Journal ids built from a text prefix: the thermal history rejects any request id that is not a GUID (`thermal_history.rs` validation), so loop steps use `step_id(trigger, "fans")`; the halt therefore remembers the owner and step ids instead of matching a prefix.
- `tokio::time::pause()` around loop runs: worker threads take real time and the paused clock auto-advances to the step's timeout, which drops the step and halts the loop. Move the clock with pause/advance/resume between runs and run each step through `Rig::held`.
## Watch out
- Under managed rules a preset change with manual fans (Fixed or ManualCurve) is stored for the return to Automatic, not applied.
- Several older tests assume ManualCurve has no native recipe; they are gated with `cfg!(feature = "service-fan-curve-v1")`.
- The curve feature implies live readings, so WIDE plus curve is the first lane pairing GPU clock tuning with live readings; compare capability records there with `without_gpu_clock_lane`.
