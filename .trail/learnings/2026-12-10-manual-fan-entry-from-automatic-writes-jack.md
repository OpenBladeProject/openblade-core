---
title: Manual fan entry from Automatic writes targets before flags
author: Jack
date: 2026-12-10
branch: fix/rz09-0409-automatic-to-fixed-fans
cost: { minutes: 29, tokens: 102772 }
touches:
  - docs/experimental-blade-reference.md
  - docs/source-reviewed-blades-issue-949.md
  - docs/source-reviewed-thermal-967.md
  - src/OpenBlade.Protocol/ExperimentalBladePort.Fans.cs
  - tests/OpenBlade.Protocol.Tests/Blade18FanAckTests.cs
  - tests/OpenBlade.Protocol.Tests/Blade18FixedFanTests.cs
  - tests/OpenBlade.Protocol.Tests/Blade18ManualCurveTests.cs
  - tests/OpenBlade.Protocol.Tests/ExperimentalThermalExpansionTests.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.DynamicFanRanges.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.LegacyCurves.cs
---

## Decided
On 2026-12-09 the user chose "targets first, then flags" for manual fan entry from Automatic on every ExperimentalBladePort backend (issue #1032, RZ09-0409). Entry reads both 0D/81 stored targets exactly (zone/class checked, no range admission), writes and confirms each requested 0D/01 target while both flags are still Automatic, then sets the 0D/02 manual flags and requires both targets to read back unchanged. Fixed-to-Fixed changes still require admitted stored targets because those are the restoration baseline. This supersedes the 2026-11-14 "no preparation write" and "admit retained targets against the range union" rules for Automatic entry only.
## Tried and ruled out
Comparing out-of-range stored targets by equality while keeping flags-then-targets: manual control would briefly run on an unreviewed stored value, and a failed first SET would pause writes there. Waiting for another reporter export first: the vendor source already settled the order question.
## Watch out
Evidence: every one of the 22 pinned Synapse middleware builds (6737.* per product, 2592 for 616) has a cleanUpDevice path that sets the fans Automatic and then setThermalFanSpeed(1,1,45). Synapse's own manual entry is flag then target per fan, so the inverted order is not Synapse's entry sequence; EC retention of a target written in Automatic is checked by readback each time, not proven by source. Exact reads record FanTargets "Confirmed" with Fan1StoredTargetRpm, not Fan1TargetRpm, so diagnostics distinguish them from admitted values. Automatic-entry exchange count for 0245 is 55.
