---
title: "Open-issue triage: 1062 supersede, 1041 closure, 1038 reply"
author: Jack
date: 2026-12-12
branch: fix/native-begin-supersede-preparation
---

## Decided
- #1062 (owner, 2026-12-11): a later Begin may supersede an abandoned native epoch preparation that stopped before the frontier write, only when its package.bin is byte-identical to the incoming package. Evidence is kept, never deleted. At or after the frontier write still needs explicit recovery. Begin also holds evidence handles from creation instead of closing and reopening them.
- #1041 closed: #1057 fixed the staging residue on feat/rust-windows-backend; the writer.lock/custody.lock oplock exposure (bounded 742) is accepted and tracked in cutover PR #1055's body.
- #1038 (RZ09-0370) stays open, waiting for the reporter's diagnostics export (hid-descriptors.json from #1066) to get the PID 0270 report geometry for Function Key Primary.

## Tried and ruled out
- Making custody.lock private alone: closes nothing while the root and root.bin stay holdable.

## Watch out
- PRs merged into feat/rust-windows-backend do not auto-close issues; close them by hand.
- Upgrade-path Begin already tolerates abandoned pre-frontier epoch folders; only first install fenced them (UnknownBootstrapHistory via WindowsNativeRecoveryState.Inspect's exact {owner, root.bin, writer.lock} set).
- Mailbox-handoff preparations publish positive origin intent before the frontier; check them separately before superseding.
