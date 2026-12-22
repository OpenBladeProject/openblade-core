---
title: How Setup recovers an interrupted native install
author: Jack
date: 2026-12-22
branch: fix/setup-interrupted-native-install
touches:
  - docs/windows-native-package-epochs.md
---

## Decided
- A folder in Program Files is resolved from the journal of its own run and from which folders exist, never from its name or age. A backup is deleted only after the journal says finished.
- An epoch folder that nothing selected is moved out of the store, not retired: a retirement needs the complete signed preparation, and a power loss can cut any file off. Released managed builds then see the verified bootstrap that they already accept.
- When a native run closes the records of an epoch that never started, it also puts the managed service path back. The records come first, because closing them is the proof. An ordinary Setup refuses a Service in the store by its path alone.
- A store entry that is being deleted counts as contention for the managed Service, so Windows starts it again.

## Tried and ruled out
- Renaming the whole store: the writer lock inside it is held.
- Restoring the managed path from an ordinary Setup: it cannot prove that nothing started.

## Watch out
- This replaces the last sentence of the note about a rerun of a mailbox package. A torn preparation and a crash before the frontier have a recovery path now.
- A mailbox preparation with preparation.bin belongs to the managed Service. Setup leaves it, and refuses until that Service has cancelled it.
