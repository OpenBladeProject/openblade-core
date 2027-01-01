---
title: The complete native Service feature set and what a wider build changes in tests
author: Jack
date: 2026-12-23
branch: fix/native-hyperboost-with-power-observation
---

## Decided

- The finished native Service ships every `service-*` feature of `tools/openblade-windows-host/Cargo.toml` except `service-metadata-only-v1` (build.rs refuses it beside the hardware composition) and the two `service-fan-stop-guardian-v1` and `-host-v1` features (the guardian's own process; `lib.rs` refuses them in the Service). `$complete` in `rust.yml` names the set by its 14 roots; the rest are implied. A new Service feature goes there and to the last lint lane.
- With `service-power-observation-v1` a status publishes the class a step confirmed. Two effects that are managed's own: owned HyperBoost then no longer blocks `writesBlocked` (`PublishVerifiedDeviceObservation`, `!powerSourceConfirmed && ownsHyperBoost`), and `desiredState` moves from the coarse source's fallback to that class's saved setting.

## Tried and ruled out

- Comparing `desiredState` across a write from the first `getStatus`: before any request captured the user's store that status carries placeholder defaults, so the comparison proves nothing. Take the store first, confirm the class, then compare.

## Watch out

- A metadata refresh cut short on a loaded host publishes Windows power as unknown. Read a status with `projected` (thermal_presets.rs) where saved intent is compared, not with one `rig.get()`.
