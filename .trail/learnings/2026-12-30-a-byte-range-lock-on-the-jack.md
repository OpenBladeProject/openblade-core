---
title: A byte-range lock on the last owner record ends no custody
author: Jack
date: 2026-12-30
branch: fix/native-activation-held
---

## Decided
- A holder or a byte-range lock never ends the custody of the last owner record: the process has that record in hand (`owner_custody.rs`) and reads it through `paths::Unlocked`. Every proof still checks the link count, the protection and the final path.
- This replaces what "The second try of a roll proves which segment it accepts" says about a held owner record. `verify_reservation` and the lenient branch of `Storage::reserve_rows` are gone, and a fatal admission in a reservation is always lost custody.

## Tried and ruled out
- `driver_trust::content_hash` for the proof. It is the same `Unlocked` read with a hash and the driver's error texts, and it is compiled only with the guardian host.
- Treating error 33 as a holder and excusing it. The proof would then say nothing about the record for as long as somebody keeps the lock.

## Watch out
- `held_elsewhere` still looks behind a fatal admission. Only a start that failed to read the history back after a fold has no record in hand, and such a process never writes.
- `ReadSource::activate` keeps the operation lane while it waits, up to a second. Status reads and cleanups of the same source queue behind it. Stop and suspend take no lane.
