---
title: Native cooling pad follows plugged-in on an unnamed charger
author: Jack
date: 2026-12-30
branch: fix/native-pad-profile-power
touches:
  - ".github/workflows/rust.yml"
  - docs/windows-native-cooling-pad.md
  - tools/openblade-windows-host/src/service_status.rs
  - tools/openblade-windows-host/src/service_status/cooling_pad.rs
  - tools/openblade-windows-host/src/service_status/cooling_pad_tests.rs
  - tools/openblade-windows-host/src/service_status/fan_stop.rs
  - tools/openblade-windows-host/src/service_status/object_tests.rs
  - tools/openblade-windows-host/src/service_status/one_shot.rs
  - tools/openblade-windows-host/src/service_status/profile_power.rs
  - tools/openblade-windows-host/src/session_native/display_query/refresh_cycle_tests.rs
---

## Decided
- Published `writesBlocked` is always true at rest on the native Service (no fresh laptop read), so the cooling pad cannot use it to pick saved settings. `writes_held` carries the same blocks without the fresh-read and device-verification terms; the pad and the Agent share `profile_power_source_unless`.
- `writesBlocked` itself and every write admission are unchanged.

## Tried and ruled out
- Reusing `writes_blocked` for the pad rule: the pad never followed plugged-in on a live publication.
- Including `!device_verified` in `writes_held`: the derivation runs before device verification is set.

## Watch out
- A new late write block must go through `add_write_block`, or the pad will not see it.
- With `service-power-observation-v1` an adapter level of 5 classifies as USB-C; use the `power_class` test rig's rejected adapter query for an unnamed charger.
