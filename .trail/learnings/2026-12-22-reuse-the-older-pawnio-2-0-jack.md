---
title: Reuse the older PawnIO 2.0 Program Files service layout
author: Jack
date: 2026-12-22
branch: fix/legacy-pawnio-install
cost: { minutes: 10, tokens: 240165 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/so6120-cpu-temperature-source.md
  - src/OpenBlade.Platform/PawnIoRuntimeAdmission.cs
  - src/OpenBlade.Platform/WindowsDriverApiTrust.cs
  - tests/OpenBlade.Platform.Tests/PawnIoRuntimeAdmissionTests.cs
  - tests/OpenBlade.Platform.Tests/WindowsDriverApiTrustTests.cs
---

## Decided
Issue #1089's log shows the pre-2.1.0 PawnIO layout: ServiceType=1, StartType=2, ImagePath=\??\C:\Program Files\PawnIO\PawnIO.sys, with no Root\PawnIO device or DriverStore package. PawnIoRuntimeAdmission now reuses exactly that layout when the driver carries a trusted Microsoft hardware-compatibility signature and no live PnP device exists. Setup and the CPU helper share the path. The 2.0.0 source has the same \Device\PawnIO path and load/execute IOCTLs.

PawnIO.sys is dual-signed: namazso is primary and Microsoft is nested (measured on 2.2.0). VerifyAuthenticodeFile reads only the primary signer, so it rejects the file. Use WindowsDriverApiTrust.VerifyEmbeddedSignature, which checks each signature with WSS_VERIFY_SPECIFIC.

## Tried and ruled out
Accepting StartType 2 alone is not enough: the DriverStore path, catalog and device checks each reject this layout next. Do not run the bundled 2.2.0 installer over it: its release notes describe upgrading without uninstall only from 2.1.0. Making the CPU-temperature prerequisite non-fatal remains a separate product decision.

## Watch out
No 2.0.x binary was inspected. That its driver embeds Microsoft's signature is inferred from the 2.2.0 file and upstream's submission cab layout, so the reporter must retest. RZ09-0330 was already a supported model; the report's device-support label did not mean a missing model.
