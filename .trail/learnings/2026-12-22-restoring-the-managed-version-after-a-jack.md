---
title: Restoring the managed version after a native install fails early
author: Jack
date: 2026-12-22
branch: fix/native-install-rollback-fence
touches:
  - src/OpenBlade.Setup/SetupCommandRunner.cs
---

## Decided
A managed-to-native install that fails before the native start retires its own epoch, after the payload rollback is confirmed and before Setup restores the managed Service. The proof that nothing started is read from disk under the writer and attempt custody. A preparation without a frontier is finished with the same bytes and then retired, or left to its managed mailbox transfer when preparation.bin exists. An unreadable store entry is its own result: custody and Setup refuse it, the Tray relies on the Service ImagePath.

## Tried and ruled out
Deleting or marking an unselected preparation: custody would need a new accepted record and older builds could not read it. Widening what custody accepts: a wrong acceptance is worse than a refused start.

## Watch out
Neither RetainView nor RetainFixtureView copies test publication hooks. The epoch writer must be released before the Service is restored, because its admission takes the same lock. A crash before the frontier still leaves the fence.
