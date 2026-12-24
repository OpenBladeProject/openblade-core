---
title: How a native start judges sealed history and held record files
author: Jack
date: 2026-12-23
branch: fix/native-unclean-end-recovery
---

## Decided

- A native start is judged in one order in `clean_end`: a journal in doubt, then a last run that is still Active or Retiring, then the sealing of closed runs, then the room for one more run. A launch without a drain changes only the name of the refusal (`UndrainedLaunch` for `UnretiredOwner`), never the answer.
- An epoch counts as started when an owner run or a journal reference names it. Sealing moves runs out of the record files, so the retirement of an epoch that never started asks the whole loaded history (`Epochs` and `References`), not the files.
- When another program holds the staged file of an owner, launch, drain or read-run record, the record is written again under a second stage name, inside the same deadline.

## Tried and ruled out

- Writing the record in place when its stage is held. A cut leaves a torn file under the record's own name, which both readers refuse for good. A left-over stage is ignored by both.
- A time of its own for the second stage. The deadlines add up and Stop runs out of its budget.

## Watch out

- With its run Retired, a missing drain does not stop the next start. A holder of both stages for the whole deadline therefore costs one record and no recovery.
- The journal, Driver-mode and one-shot records in the owner folder still use `replace_staged`, without the deadline of `held_file`.
- Compare the readers over generated histories as well as over the fixed vectors: the vectors have no history with sealed files, runs that were only reserved and an undrained launch together.
