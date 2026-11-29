---
title: Admitting RZ09-0369 (product 623) from product 582 equivalence
author: Jack
date: 2026-11-29
branch: feat/rz09-0369-support
cost: { minutes: 30, tokens: 91845 }
touches:
  - CHANGELOG.md
  - docs/source-reviewed-blades-issue-1023.md
  - tests/OpenBlade.Tray.Tests/Fixtures/DriverCatalogApplicability.json
  - tests/OpenBlade.Tray.Tests/Fixtures/README.md
  - AGENTS.md
  - Directory.Build.props
  - README.md
  - README.ru-RU.md
  - README.zh-CN.md
  - docs/experimental-blade-support.md
---

## Decided
- RZ09-0369 (1532:026F) is Synapse product 623 (Dana6). Product IDs equal the decimal USB PID, so 0x026F maps to 623.
- 623 shares product 582's code once Sentry UUIDs, 40-hex release IDs, the webpack namespace (project_anne_danaN) and source-map names are normalized. Compare against 582, not 616, because 616 uses a different toolchain and a token diff against it is noise.
- Admission mirrors RZ09-0300/0351: Balanced 0, Gaming 1 and Creator 2, plus dynamic fans at 4200-5400 RPM per preset, brightness-only lighting, observed-only Gaming GPU OC and ordinary thermal on unclassified external power. Silent and Custom are not in the middleware, so they are not admitted.

## Tried and ruled out
- Adding the local evidence JSON path to per-feature evidence sources. ExperimentalEvidenceCatalogTests only allows pinned Synapse URLs on thermal models (and ObservedFeaturesReview last for observed features). Reference the manifest in a code comment instead.

## Watch out
- Adding a model touches more ledgers than the catalog: lighting-coverage and complete-lighting-pass (both test-enforced), plus unclassified-external-thermal and observed-features. The last one is hand-formatted JSON, so edit it as text.
- When relocating a "[]" excerpt by text match, you get the first "[]" in the file. Re-anchor short excerpts on their surrounding text.
- Cloning catalog decisions with {...base} keeps base.modelNumber. Override it, or Applicability.Tests fails with "exactly one review for every supported model".
- The catalog fixture pins a core commit, so commit and push core first, then the catalog PR, then copy its applicability.json back into OpenBlade.Tray.Tests.
- Native build needs the pinned toolchain: CARGO_HOME/RUSTUP_HOME=C:\tmp\openblade-rust-1.99.1\{cargo,rustup} plus the VS Installer dir (vswhere) on PATH.
- CpuVoltageHostStateTests.LiveHostStillRequiresExactImageSessionAndLifetime fails under a subst drive because the image path and ProcessPath differ. It is environmental.
