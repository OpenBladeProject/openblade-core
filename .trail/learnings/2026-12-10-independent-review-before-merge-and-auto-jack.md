---
title: Independent review before merge and auto-merge
author: Jack
date: 2026-12-10
branch: docs/review-before-merge
cost: { minutes: 2, tokens: 87036 }
touches:
  - AGENTS.md
---

## Decided
- AGENTS.md Change workflow item 12 (PR #1067): every PR gets an independent review of its final diff by a model other than the author before merge. Auto-merge is enabled only after the review and its fixes, and turned off while a review is pending. A confirmed medium-or-higher production-logic fix gets a delta review; main refreshes, version bumps and changelog-only edits do not. Branch cleanup moved to item 13.

## Tried and ruled out
- trail check flagged 6 conflicts on the new rule; all were lexical overlaps with unrelated hardware/test learnings, not a prior review-policy decision.

## Watch out
- Nothing references Change workflow step numbers, so renumbering is safe; recheck with grep if steps are added again.
