---
title: "Native Begin holds: what can still force explicit recovery"
author: Jack
date: 2026-12-12
branch: fix/native-begin-supersede-preparation
---

## Decided
- Begin keeps every evidence file, package.bin, startup-owner.bin, origin.bin and the app pin open from creation or publication, and RetainEvidence opens nothing by name. A share-none hold on those can only fail Begin before the frontier.
- A first-install retry supersedes a same-package preparation that has package.bin; one stopped before package.bin still fences (owner's rule, pending a possible release.json-based relaxation).

## Tried and ruled out
- Treating published records as "bounded 742 contention" only: a plain share-none open (not an oplock) on a record reopened after the frontier was the real post-frontier failure.
- Fixed fake values like bbbb... in single-tamper tests: they can equal the fixture's real IDs; derive tampered values from the written ones.

## Watch out
- Begin's by-name readback of current.bin right after PublishCurrent can still be held and forces explicit recovery; closing it needs Publish to return a handle on the published file (same class as the Transition readbacks).
- Probabilistic holder tests pass silently when the holder loses the race; keep a deterministic testCrashBoundary variant too.
