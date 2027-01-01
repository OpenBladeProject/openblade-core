---
title: The owned Stop cleanup needs its own origin trust
author: Jack
date: 2026-12-23
branch: fix/native-owned-stop-capture
touches:
  - docs/windows-rust-development-service.md
  - tools/openblade-windows-host/src/windows/scm/installed/readiness_tests/driver_mode_owner.rs
---

## Decided
The owned Stop's cleanup is captured and authorized on one named trust form
(`Trust` in `origin_trust.rs`, chosen by `CleanupScope::trust`). The checks
over the loaded origin are written once in `TrustedOrigin`; `Origin` and the
test rig only supply the evidence. The rigs capture the real `CleanupGuard`
through `capture_over`.

## Tried and ruled out
- A bool for the trust form: the capture passed the wrong one unseen.
- A test model of the guard (`CleanupFresh`). It skipped the capture's
  artifact check, so every test passed while each real owned Stop refused
  its keyboard release, its own fan handback and its HyperBoost exit.

## Watch out
- Stop revokes live trust before the drain. Nothing on that path may call
  `Origin::verify`, `committed`, `mailbox_mapping` or `mutation_artifact`.
- A test that releases or cleans up at Stop must first call
  `rig.origin.stop()`, as the Service does.
- `MUTATION_CAPABILITIES` ends at temporary charge, so an image with a later
  marker still admits no capture, request or cleanup.
