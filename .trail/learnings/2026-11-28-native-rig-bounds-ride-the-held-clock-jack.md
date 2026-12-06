---
title: "Native rigs: bounds ride the held clock, drops wait for events"
author: Jack
date: 2026-11-28
branch: fix/native-rig-paused-clocks
---

## Decided
- device_mode_latency now runs the keyboard job on paused time like every other latency. A slow worker retirement is device_mode_retire_after: the worker waits for the Service's held clock, never past the instant it waits for (HeldClocks::pace caps its step with Fixture::clock_wait_until), so a loaded host cannot add time between the worker and the Service's share. device_mode_retire_delay and device_mode_real_clock stay for rigs whose subject is a real-time delay.
- A bound is read where it is spent: a job's own budget on the job's clock (on_mutation_retired minus the first sent_at), a share inside the held exchange (Rig release_timed, HeldClock::Keep), because CatchUp ends the exchange by adding the host's busy time to the clock.
- A bound that ends only at the Service's own deadline while the test parks a job (held_read) runs on a clock that skips to its next timer (release_on_skipping_clock). tokio::time::timeout(HANG_GUARD) around it is the hang guard.
- A release dropped by a test is dropped at an event: parked in the hook (parked) or only its worker's retirement left (retiring). A timeout(100 ms) cancels a job that has not reached the hold or sent its setter on a loaded host.
- Rig::drain, not source.drain(), wherever the drain is expected to succeed; a held_read left Some after its release keeps every later job on the real clock, so clear it with the release.
- A test that ages a result on a paused clock by hand runs the request in a held exchange (advance inside Rig::held) so the observer wins; on a test-paused clock the Service's wait for the observer thread skips to the refresh budget.

## Tried and ruled out
- Charging a 600 ms Service-thread admission stall through the held clock (arrive(None)): the held clock bills the host's pre-job time too, so the job lost 100-150 ms of a 300 ms remainder and ended Unconfirmed instead of Exhausted. release_after_stall sets the arrival to the stall instead, which leaves the job exactly share minus stall.
- Starting a slow retirement's wait at now+delay: the Service-thread gap before the job counted, leaving the fans handback under its 0.36 s. It starts at the exchange's arrival.
- delay_at (driver_mode_record_model) on the paused job clock: the share is the Service's, and a job-clock advance never reaches it, so the revert fit and the claim test failed. Those delays stay real time with device_mode_real_clock.

## Watch out
- Signature of a host-timed bound: the test passes alone and fails at 48 busy processes with test-threads=16 (not at 24 with 4). Reproduce at that load.
- running_threads() excludes threads waiting on the clock, so a test waiting for a worker to exit also checks clock_wait_until().is_none().
- Left alone on purpose: tests that keep the real clock (keep_real_clock) because the bound is the subject, a_suspend_while_a_write_is_in_flight (real 20 ms hold, tolerant by its own comment), delay_at record rigs, and lane-level unit tests that measure 1-5 s upper bounds.
