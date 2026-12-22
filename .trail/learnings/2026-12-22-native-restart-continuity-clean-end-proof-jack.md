---
title: "Native restart continuity: clean-end proof for a later owner run"
author: Jack
date: 2026-12-22
branch: feat/native-restart-continuity
---

## Decided
A later process of the same native generation may open a new owner run only with the proof `continuity::clean_end` returns (owner_continuity.rs), taken once in `ReadLease::acquire` under the exclusion, owner writer and attempt custody handles: every earlier launch drained, owner history empty or Retired, a whole four-record run inside the 4096-record bound, and the thermal journal without a stage, authenticated, settled and with no owned fan. The journal conditions are the ones `WindowsNativeThermalHistory.Rows(requireSettled)` demands of a retiring generation, so the first process of a new generation always meets them. Both readers (native_owner_record.rs, NativeOwnerCustody.cs) share tests/data/native-owner-chain-v1.json.

## Tried and ruled out
- Deciding from the existence of the read marker: it says a process started, not how it ended.
- A lenient journal rule (allow another owner's unsettled row): Setup's exit classification hands back an unsettled row or owned fan only for the last owner, so a run over another owner's row breaks handback if it crashes.
- Tightening managed to 4095 records: the Rust loader was widened to 4096 instead, so managed stays unchanged.
- Killing the same-process condition in the C# walker by test: it is subsumed by the (epoch, process) run set, so that mutant is equivalent.

## Watch out
- Owner records are never compacted: 1024 writing runs for the life of an installation, over all generations. At the bound the process is recovery-only. This needs a checkpoint stage before cutover.
- A Stop that leaves an unsettled row, an owned fan or an interrupted rollover is not a clean end; later processes stay recovery-only until Setup retires the generation.
- The pinned predecessor reader in Deployment.Tests refuses same-generation successors, so an older Setup refuses a restarted history whole.
- `ReadLease::acquire` needs the installed origin; only the ignored private-root tests reach it.
- msys `sed -i` without `-b` rewrites CRLF files as LF; cargo-d slots can starve a lane for 10+ minutes.
