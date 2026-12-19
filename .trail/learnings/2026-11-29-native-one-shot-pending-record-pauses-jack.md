---
title: Native one-shot pending record pauses every writer
author: Jack
date: 2026-11-29
branch: feat/native-one-shot-laptop-controls
---

## Decided
- A pending native one-shot record pauses every control writer through one predicate, `ReadSource::laptop_control_pause`. The request writers reach it through `thermal_mutation::write_pause`, which checks the record first and then the thermal journal. The keepalive, the stream's clean reading, the Driver-mode owner and the temporary-charge cancel call the predicate directly. Each gate cites its managed `RequiresReconciliation` line.
- The fan handback, HyperBoost cleanup and read-only reconciliations are not paused, as in managed. A latched lighting doubt's resolution only reads, so it is not paused either.
- The pause is cached in `ReadSource::one_shot_pause`. `publish_one_shot` and the drain of a one-shot job reset it. While a one-shot worker is still in flight, the predicate returns PENDING without reading the record.
- Packaging refuses the one-shot feature because the handback has no one-shot family (`WindowsNativeHandback.cs`). Admitting it needs a managed change first.
## Tried and ruled out
- Asserting `writesBlocked` in a status: native publishes `writesBlocked` true on every status except the one an applied thermal mutation returns, so it cannot show the pause.
## Watch out
- `admit_trigger` has two callers: `request_triggers.rs` and `lifecycle_triggers.rs`. Only the profile-triggers lane compiles the second one.
- The `compiled_identity` test in `profiles.rs` lists every capability marker that build.rs appends. Add a new marker there, or any lane that combines it with profiles fails.
- Mutation survivors: the drain's cache reset and the one-shot `fan_unsettled` gate have no rig test. Making a one-shot worker outlive its deadline needs a real-clock stall.
