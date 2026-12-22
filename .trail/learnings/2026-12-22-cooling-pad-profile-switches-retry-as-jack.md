---
title: "Cooling pad profile switches: retry as a switch, never as a start"
author: Jack
date: 2026-12-22
branch: feat/cooling-pad-profiles
cost: { minutes: 24, tokens: 167316 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/application-profiles.md
  - docs/cooling-pad.md
  - src/OpenBlade.Contracts/ApplicationProfiles.cs
  - src/OpenBlade.Contracts/CoolingPadControl.cs
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
  - src/OpenBlade.Contracts/Profiles.cs
  - src/OpenBlade.Core.Native/NativeProfilePolicy.cs
  - src/OpenBlade.Service/CoolingPadControlRuntime.cs
---

## Decided
- A profile switch that fails with nothing uncertain is retried as a switch. A start applies every saved part, so it would overwrite lighting chosen on the pad or Synapse's settings under Notify me.
- If nothing was written, control stays, and both Requested and the previous ownership record are put back. If something was written, unfinishedSwitch holds the profile until the switch is finished, with the same back-off as a start.
- A refused switch stops control until the next start.
- Profile saves are refused when the status frame, with the largest lighting active, would not fit the 64 KiB IPC limit. Growth is compared by serialized size, so an oversized set can still shrink.
## Tried and ruled out
- Requesting a start after a failed switch: it overwrote outside changes.
- Clearing followedProfile to force the retry: a page edit then saved the profile's settings as the page's own.
- Comparing frame sizes with long.MaxValue for oversized sets: two oversized sets compared equal, so growth was accepted.
## Watch out
- Set wrote after every completed device write, lighting included. Missing one makes the next check take OpenBlade's own write for an outside change.
- An equal target may be skipped only while control is Active or no journal is retained.
- Only profile saves are size-checked. A very large lighting sequence set by hand afterwards can still push the status over the limit.
