---
title: Promote a nightly to stable when Unreleased is empty
author: Jack
date: 2026-12-19
branch: docs/release-0.87.0
touches:
  - CHANGELOG.md
---

## Decided
- Stable 0.87.0 (PR #1085) promotes 0.87.0-nightly.124. Unreleased was empty, so the stable section is one plain paragraph that points at the nightly sections 119-124. The GitHub release notes list those bullets merged by category.
- The [0.87.0] comparison link starts at v0.87.0-nightly.124. [Unreleased] compares v0.87.0...HEAD.

## Tried and ruled out
- Git Bash sed -i on CHANGELOG.md in a C:/tmp worktree with autocrlf: it silently rewrote the file with LF line endings and the match failed. Edit through PowerShell [IO.File] with explicit CRLF instead.

## Watch out
- Only the Unreleased section is parsed, so a paragraph without a category in a stable section is safe.
- The next nightly resolves its baseline from the v0.87.0 tag, which is only created when the release is published. Publish soon after merging, before any nightly runs.
