---
title: "Native owner and launch histories: sealed files instead of a checkpoint"
author: Jack
date: 2026-12-22
branch: feat/native-owner-history-checkpoint
---

## Decided
A process that found a clean end folds old closed owner runs (64 a file, `owner-runs-N.bin`, owner_seal.rs) and drained launches (64 a file, `launches-N.bin`, native_package/sealed_launches.rs), and deletes the read-run pairs of earlier retired processes. The sealed files keep every run's generation, process and nonce, because all four owner records and both launch records follow from those. Both readers derive the exact bytes and admit them as record files, so commitments and proofs do not change. This replaces the 1,024-start limit in the restart continuity learning. Both languages share tests/data/native-owner-runs-v1.json. Setup only reads.

## Tried and ruled out
- A larger bound: the start time still grows with every start.
- Pruning, or a checkpoint that keeps only a digest: every thermal row joins its owner's nonce, and process and nonce reuse must stay refused.
- A separate checkpoint file for each sealed file: the first record file already binds the last sealed digest.

## Watch out
- The last closed run always stays in record files. A history that ends in a sealed file is refused.
- Sealing is upkeep: a failure leaves the history valid, but it is read again and must end in the same record (`Unclean::OwnerSeal`).
- Recovery-only processes never seal, so 4,096 launches after an unclean end still refuse the next start until Setup retires the generation.
- The thermal journal still grows with use and every start authenticates all of it, about 15 ms for each MiB in an optimized build.
- A launch file sorts by the ordinal order of `pid-created.bin`, not by number.
- Any user who may list `attempts` can hold a record there with an attribute-only oplock, which no share mode refuses, and then a rename or delete of it waits for as long as they like. Use `held_file` for both, never `rename_same_directory` or `mark_for_deletion` directly in such a folder.
- A bound on each call does not bound a fold: a holder that lets go just in time costs it again for every file. A fold also has an end (`Folder::until`), and tests that fold many files give it a generous one.
- Do not open a new file again by name after its rename: a scanner may have it open. Check the final path of the handle that renamed it.
