---
title: Rust guard negative tests must not regenerate the lockfile
author: Jack
date: 2026-12-02
branch: fix/rust-guard-yanked-lock
cost: { minutes: 8, tokens: 113548 }
touches:
  - rust/Cargo.lock
  - rust/Test-WorkspaceCheck.ps1
---

## Decided
Test-WorkspaceCheck.ps1 re-resolves each mutated manifest with `cargo update --workspace --offline`, not `cargo generate-lockfile --offline`. Registry packages keep their committed versions, so a crates.io yank cannot break CI (PR #1037). pin-project-lite moved to 0.2.19 (0.2.16-0.2.18 yanked; soundness fix).
## Tried and ruled out
Bumping only the lock fixes today but leaves the next yank to break every Rust job again.
## Watch out
A warm local CARGO_HOME hides yanks because its sparse index entries are stale; reproduce with a fresh empty CARGO_HOME plus `cargo fetch --locked`, as CI does.
