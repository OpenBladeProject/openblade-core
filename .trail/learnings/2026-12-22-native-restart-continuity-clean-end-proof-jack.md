---
title: "Native restart continuity: clean-end proof for a later owner run"
author: Jack
date: 2026-12-22
branch: feat/native-restart-continuity
---

## Decided
A later process of the same native generation may open a new owner run only with the proof `continuity::clean_end` returns (owner_continuity.rs), taken once as the read run begins (`read_run::Run::begin`, called from `ReadLease::acquire`) under the exclusion, owner writer and attempt custody handles: owner history empty or Retired, a whole four-record run inside the 4096-record bound, and the thermal journal without a stage, authenticated, settled and with no owned fan. A launch without a drain record does not end native control and guards nothing: while its own owner run is open it only names the reason (`Unclean::UndrainedLaunch`), where `Unclean::UnretiredOwner` refuses the same history. The journal conditions are the ones `WindowsNativeThermalHistory.Rows(requireSettled)` demands of a retiring generation. A new generation does not always meet them: after Setup hands back an exited owner, the history still ends in that open run over its unsettled journal. A recovery-only process reports `writesBlocked` and says in the status message what is off, why and what to do (`Unclean::message`, `Snapshot::with_recovery_only`). The Tray does not show that message yet, and no admitted package serves the diagnostics export, so the text asks for a report of itself. Both readers (native_owner_record.rs, NativeOwnerCustody.cs) share tests/data/native-owner-chain-v1.json.

## Tried and ruled out
- Deciding from the existence of the read marker: it says a process started, not how it ended.
- A lenient journal rule (allow another owner's unsettled row): Setup's exit classification hands back an unsettled row or owned fan only for the last owner, so a run over another owner's row breaks handback if it crashes.
- Tightening managed to 4095 records: the Rust loader was widened to 4096 instead, so managed stays unchanged.
- Killing the same-process condition in the C# walker by test: it is subsumed by the (epoch, process) run set, so that mutant is equivalent.

## Watch out
- Owner records are never compacted: 1024 writing runs for the life of an installation, over all generations. At the bound the process is recovery-only. This needs a checkpoint stage before cutover.
- A Stop that leaves an unsettled row, an owned fan or an interrupted rollover is not a clean end, although it retires its run; later processes stay recovery-only. Setup is not a way out at this tip: it classifies unsettled rows only for a last owner that is not Retired, and it refuses a generation with an undrained launch other than that owner's (P41 changes this).
- Refusing every undrained launch was a regression: a start that ended before it opened a run, or after its run was Retired, sent no firmware setter, and at the base the next process wrote.
- The pinned predecessor reader in Deployment.Tests refuses same-generation successors, so an older Setup refuses a restarted history whole.
- `ReadLease::acquire`, `ReadLease::unclean_end`, `Origin::undrained_launches` and `Store::activate_first` need the installed origin and its protected roots; no test reaches them, the ignored private-root tests included (they use `Store::injected` and a custody double). The decision itself is driven through `Run::begin` over real files.
- A new Rust test module runs in CI only if a filtered lane in rust.yml names it; the list near line 1516 is the lint list.
- msys `sed -i` without `-b` rewrites CRLF files as LF; cargo-d slots can starve a lane for 10+ minutes.
