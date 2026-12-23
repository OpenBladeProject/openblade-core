---
title: How an ordinary Setup recognizes a native version
author: Jack
date: 2026-12-22
branch: fix/setup-native-predecessor
touches:
  - docs/windows-native-package-epochs.md
  - build/Test-NativeSetupLifecycle.ps1
---

## Decided
- A Setup without native support recognizes a native Service only by its image path inside ProgramData\OpenBlade.NativeEpochs (WindowsNativeEpochFiles.RunsFromStore, shared with the Tray). It stops install and uninstall before any change. All 69 published releases register the quoted Program Files path as LocalSystem with automatic start, but users change the start type by hand, so an exact match with that registration must not be a reason to refuse.
- Uninstall refuses too: deleting the Service while the epoch stays Committed fences every managed Service.
- The refusal is in SetupCommandRunner, after the check that ignores a superseded bundle's uninstall. Burn runs that uninstall after a native bundle replaced a managed one, and it must return 0.
## Tried and ruled out
- Refusing in CaptureInstallLifecycleStateAsync breaks that superseded bundle uninstall.
- Adding the rehearsal to the Rust fixture harness: it needs no Rust fixtures. build/Test-NativeSetupLifecycle.ps1 runs it.
## Watch out
- WindowsSetupPlatformTestFactory throws for unscripted service control, service configuration, Service process and pipe. Never set these seams back to the product defaults in a test or a mutant: they ask the computer that runs the test.
