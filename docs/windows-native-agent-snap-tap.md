# Native Agent SnapTap (Windows hook)

The managed Session Agent runs SnapTap through `SnapTapProcessCoordinator`,
which supervises an `--snap-tap-input` helper (`SnapTapInputHost`) that runs
either the Windows low-level hook (`SnapTapWindowsHookLoop`) or the Razer
driver backend ([SnapTap](snap-tap.md)). The native Agent candidate builds the
Windows-hook backend with `agent-snap-tap-windows-v1`. The feature is off by
default. Its build records the marker `session-snap-tap-windows-v1`, and both
package readers (`native_package::capabilities` and `NativeArtifact.Inspect`)
refuse an image that carries the feature or the marker by name (the
`WindowsNativeEpochTests` row covers the managed reader). No stage selects it
yet: a user whose saved backend is the Razer driver, the default, would get no
SnapTap from a native Agent until the driver backend is ported.

The role touches no hardware, sends no Service request and installs no driver.
It owns only its own A/D low-level hook, under AGENTS.md architecture rule 6
("SnapTap and function row").

Native paths:

- `rust/crates/openblade-platform-windows/src/snap_tap.rs` and `adapter/`: the
  priority policy, the exact-host admission rules and the hook and timer loop
  (feature `snap-tap-hook` exposes `run_windows` and its `Host`). See
  [Windows SnapTap Rust replay](../rust/docs/windows-snap-tap-parity.md).
- `tools/openblade-windows-host/src/session_native/snap_tap/`: the role.
  `preference` reads the selection, `coordinator` owns one worker, `worker`
  runs one hook lifetime, `marker` is the ownership journal, `status` and
  `publisher` write the status file, `time` reads and writes the managed
  instants, and `system` supplies Windows evidence.
- `tools/openblade-windows-host/src/session_native/driver_journal.rs`: the
  driver-journal guard the function row and SnapTap share.
- `tools/openblade-windows-host/src/session_native/ui_preferences/input.rs`:
  the keyboard backend reader and the polled preference the function row and
  SnapTap share.
- `tools/openblade-windows-host/tests/data/snap-tap-windows-vectors.txt`:
  managed outputs recorded by `SnapTapWindowsNativeVectorTests` (it runs the
  real managed classes) and replayed by the platform and Agent tests: the
  repeat cadence, layout-mapped release admission, exact-host admission,
  priority-core ordering and repeat, ownership-marker binding and discard, and
  the status file bytes. `ui-preference-vectors.json` records the managed
  `snapTapEnabled` and `snapTapBackend` reads.

## What this stage does

- **Selection.** The supervisor polls
  `%LOCALAPPDATA%\OpenBlade\preferences.json` once a second by length and write
  time. It reads `snapTapEnabled` (default false) and `snapTapBackend` (default
  Razer driver; an undefined number reads as unknown) as managed
  `LoadInputPreferencesAsync` does; a failed read keeps the previous values.
  The hook runs only while SnapTap is enabled with the Windows-hook backend.
- **Restart authority.** The coordinator follows
  `SnapTapProcessCoordinator`. Turning the selection off is an Off generation:
  it stops the worker, publishes Off and clears the latch. An unrequested or
  unsuccessful exit latches until the next Off generation, and the worker's
  terminal status is republished, or a `TerminalStatusUnavailable` failure
  with the exit code when there is none. A stop waits 2 s and reports
  `StopTimedOut`; the late worker is observed, never replaced while it runs.
  A failed status write, a failed start and a supervision panic latch too.
  Ownership stays unresolved after a failure that may have submitted input
  until a retried worker proves its own clean stop.
- **Worker.** Each hook lifetime runs managed `SnapTapInputHost` and
  `SnapTapWindowsHookLoop` in order: a fresh preference read, the stop check,
  the managed per-session and per-user mutexes
  (`Local\OpenBlade.SnapTap.windows-hook.*` and `Local\OpenBlade.SnapTapPair.*`,
  so a managed helper and the native role exclude each other), the stop and
  preference again, the driver-journal guard, exact-host admission (exact
  product strings, active console, complete controller scan, no competing
  controller), the keyboard repeat settings, and only then the ownership
  marker and the hook. Exit codes match the managed helper (0 clean, 1 failed,
  3 admission, 4 recovery).
- **Ownership marker.** `%LOCALAPPDATA%\OpenBlade\snaptap-windows-ownership.json`
  is created exclusively and flushed before the hook installs, with the
  managed fields (boot identity, process, start time, version, executable path
  hash). A clean retirement deletes it only while it is unchanged. A marker
  from the same boot refuses with `WindowsOwnershipRecoveryRequired`; a valid
  marker from an earlier boot is discarded under the managed `CanDiscard`
  rules; anything unreadable refuses with `WindowsOwnershipObservationFailed`.
  An unclean retirement keeps the marker.
- **Status.** `%LOCALAPPDATA%\OpenBlade\snap-tap-status-{session}.json` is
  written byte for byte as managed `SnapTapStatusStore` writes it, through a
  temporary file and an atomic replace, from a writer thread that keeps one
  pending status and drops older ones. The hook thread never touches a file.

## Not part of this stage

- The Razer driver backend: codec, discovery, package trust, supervisor and
  worker, journals, the rule-6 rearm budget, the delivery tracker, the
  keyboard-driver status file, and the function row's driver selection
  through the one driver helper. See the slices below.
- Physical validation of the native hook: callback and SendInput order,
  typematic takeover, session and desktop transitions.

## Deviations from managed

- The worker is a thread of the Agent, not a helper process, and a panic in
  it exits with −1. Its hook is its own `WH_KEYBOARD_LL` on its own thread
  beside the function row's and the special keys' hooks; the key sets are
  disjoint and every hook passes other and injected keys on, so their order
  does not matter. If the Agent ends abruptly the hook ends with it and the
  marker stays, so SnapTap reports recovery until Windows restarts. Managed
  keeps the marker only when its own helper process ends abruptly; its helper
  watches the Agent and still releases the marker when the Agent crashes. Here
  a crash in any Agent role, a forced end of the Agent or a sign-out while
  SnapTap is armed leaves it. Shutting down with Fast Startup keeps the boot
  time, so only Restart clears it. The Agent has no orderly session-end path
  to release it, and managed has none either.
- Low-level hook calls also arrive while the worker waits inside its own
  `SendInput`, when the policy is busy. The hook passes such an A or D edge
  on and queues it, and the worker settles it as a forwarded edge right
  after the call. A release of the held key during a restored-key repeat
  ends the hold and is released once more; managed handles it reentrantly,
  keeps its winner and may leave one repeated press after the release. A
  press of the same key later in that call skips the extra release, so both
  end with the key down. A press during the extra release itself may leave
  the key up until its next typematic repeat. More than eight such edges in
  one call fail the run; edges during the retirement release belong to
  Windows.
- The 500 ms admission age starts once the marker is held, as managed
  constructs its input loop after creating the marker.
- The driver-journal guard refuses while `snaptap-driver-ownership.json`
  exists at all, where managed admits one that excludes SnapTap or comes from
  an earlier boot. Without the driver backend there is no driver coordinator
  to wait for (managed `canStartChild`); the guard stands in for it.
- A marker `HelperStartedAt` without an offset is refused as unreadable;
  managed reads it as local time.
- The boot identity comes from the kernel boot time
  (`NtQuerySystemInformation`), truncated to microseconds as the WMI
  `LastBootUpTime` managed reads is.
- Failures carry the Win32 error code only, without .NET exception fields,
  and two reasons have native names: `WorkerPanicked` and the hook callback
  failure.
- The worker hands its terminal status to the coordinator directly instead of
  the coordinator reading the status file back.

## Tests

Run the role's tests from `tools/openblade-windows-host`:

```powershell
cargo test --locked --bin openblade-windows-agent-candidate --features agent-snap-tap-windows-v1 snap_tap
```

They replay the managed vectors, run the worker over a scripted machine and
hook loop with the real marker file and publisher, run the coordinator over
scripted workers, and run the supervisor thread against a preference file.
No test installs a hook, opens a mutex the product uses, or reads the
registry. The platform tests run with
`cargo test --locked -p openblade-platform-windows --features snap-tap-hook`.

## Remaining slices

1. Shared driver-journal reader and ownership coordination between the
   SnapTap and function-row roles, and the keyboard-driver status file.
2. Driver protocol and discovery: the 90-byte codec, hook-session ordering,
   exact-model profiles and package trust.
3. Driver worker: the priority core over driver packets, the delivery
   tracker, the function-row context, desktop and focus pauses.
4. Driver supervisor: the worker process and job, journals with owner
   evidence, the rule-6 rearm, terminated-owner recovery and explicit retry,
   as the single owner of the A/D and F1-F12 set.
5. The function row's driver selection through it, and the product switch.
