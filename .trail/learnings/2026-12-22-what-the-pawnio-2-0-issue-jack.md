---
title: What the PawnIO 2.0 issue log does and does not prove
author: Jack
date: 2026-12-22
branch: fix/legacy-pawnio-install
cost: { minutes: 7, tokens: 29591 }
touches:
  - docs/so6120-cpu-temperature-source.md
  - src/OpenBlade.Platform/PawnIoRuntimeAdmission.cs
  - tests/OpenBlade.Platform.Tests/PawnIoRuntimeAdmissionTests.cs
  - tests/OpenBlade.Platform.Tests/WindowsDriverApiTrustTests.cs
  - CHANGELOG.md
  - Directory.Build.props
  - src/OpenBlade.Platform/WindowsDriverApiTrust.cs
---

## Decided
The #1089 log proves only the service type, start type and image path. Setup stopped before any device or DriverStore check, so the absence of Root\PawnIO and a DriverStore package is inferred from the upstream 2.0.0 source. This corrects the wording of the earlier PawnIO 2.0 layout learning.

## Watch out
A reporter with both the old service and a live Root\PawnIO device is rejected with an uninstall instruction.
