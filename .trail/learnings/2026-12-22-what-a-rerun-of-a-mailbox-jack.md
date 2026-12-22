---
title: What a rerun of a mailbox native install closes
author: Jack
date: 2026-12-22
branch: fix/native-install-rollback-fence
---

## Decided
A mailbox package's rerun closes a never-started epoch before the handoff capture and then always stops. The handoff needs the managed Service running, and only the previous installer brings it back. The proof is RetireNeverStarted, so a Provisional epoch a crash left behind closes too. Whatever custody refuses keeps the old handoff refusal.

## Watch out
The previous installer never opens the native store, so telling a user to run it first repairs nothing while the epoch is open. The graphical installer cuts each failure message at 240 characters and the joined recovery failures at 512, so keep the next step inside the first and put it before the other reasons. A torn preparation and a crash before the frontier have no recovery path yet.
