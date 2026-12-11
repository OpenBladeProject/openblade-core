---
title: Native manual fan curve domain and its Service blockers
author: Jack
date: 2026-12-10
branch: feat/native-fan-curve
touches:
  - rust/crates/openblade-domain/src/fan_curve.rs
  - rust/crates/openblade-domain/src/fan_history.rs
  - rust/crates/openblade-protocol/src/fan.rs
  - src/OpenBlade.NativeCustody/WindowsNativeFanHistory.cs
  - src/OpenBlade.Service/FanCurveControl.cs
---

## Decided
The managed manual fan curve's pure rules live in openblade-domain::fan_curve (feature fan-curve) and replay managed vectors recorded by FanCurveNativeVectorsTests (fan-curve-vectors.json). Interpolation rounds the scaled span half to even (C# Math.Round default) and both quantizations round half away from zero; the filter's elapsed time is TimeSpan.TotalSeconds (ticks / 1e7), so the host passes 100 ns ticks, not Duration::as_secs_f64. The safety decision (missing CPU, missing GPU without D3 evidence, 95/87 C) always uses the raw sample.

## Tried and ruled out
A native Service curve loop cannot journal its writes under the existing fan history: FanRecord::validate and WindowsNativeFanHistory.Canonical refuse intent mode 2 and a ManualCurve requested value, and every native fan setter needs a FanRecord before Prepared. Managed also writes different CPU and GPU fan targets, while FanPair::target and FanIntent carry one RPM for both channels. Recording curve steps as Fixed intents, or writing the higher target to both fans, were not adopted: the first misstates the saved request and the second changes behaviour; both need an explicit decision.

## Watch out
Round-half-to-even versus half-away in the interpolation and the >/>= deadband comparisons are equivalent mutants (proved in the slice report), so mutation runs report them as survivors. The gap reset of both filter channels is redundant with the unseeded elapsed time but is kept for parity.
