---
title: Apply cooling pad settings at every start and store them in profiles
author: Jack
date: 2026-12-21
branch: feat/cooling-pad-profiles
cost: { minutes: 30, tokens: 419439 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/cooling-pad.md
  - src/OpenBlade.Contracts/ApplicationProfiles.cs
  - src/OpenBlade.Contracts/CoolingPadControl.cs
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
  - src/OpenBlade.Contracts/Profiles.cs
  - src/OpenBlade.Core.Native/NativeProfilePolicy.cs
  - src/OpenBlade.Service/CoolingPadControlRuntime.cs
  - src/OpenBlade.Service/CoolingPadStateStore.cs
---

## Decided
- The service applies cooling pad settings at every start (service start, sign-in, wake, returning session, confirmed reconnect) under every outside-change policy. Release control is the only durable opt-out; an outside-change release lasts until the next start.
- Effective pad settings are the active application override, then the power profile, then the page's saved settings. App cooling permission always comes from the page's saved settings, and automatic applies never overwrite those.
- A retained ownership journal is continued only when settled.json says every write was confirmed. Without it, writes wait for a read.
- Profile schema 28, export schema 19 and IPC protocol 92 add the CoolingPad entry. Earlier schemas that contain one are rejected.
- No Rust change was needed: NativeProfilePolicy passes the whole CoolingPad value through in C#.

## Tried and ruled out
- Leaving "Notify me" to block the start: it made startup depend on a policy meant for changes found while control runs.
- sed -i on CRLF sources strips the CRs and fails the build with IDE0055. Normalize the whole file afterwards.

## Watch out
- ObserveConnection polls every 2 seconds, so reconnect tests must advance the clock.
- Adding a profile row changes pinned counts in CapabilityPresentationTests, WinUiShellContractTests and MainWindow.ProfileNavigation.
- The public API baseline is copied to the test output: rebuild after regenerating it, or --no-build still fails.
- WhatsNewReleaseTests.BundledChangelog fails while the newest published changelog section is a plain paragraph (0.87.0), independent of this change.
- This was tested with simulated pads only; no physical pad check was done.
