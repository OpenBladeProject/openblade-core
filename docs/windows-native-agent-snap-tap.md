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
yet.

The Razer-driver backend builds with `agent-snap-tap-driver-v1`, which
implies the Windows-hook feature and records the marker
`session-snap-tap-driver-v1`; both package readers refuse it by name too.
It adds the Agent's driver coordinator and the helper and worker modes of
the Agent image. Built with `agent-function-row-v1` too, its worker also
serves the function row (`coordinator::ROW_CONTEXT`): a driver selection of
the row starts the helper once the Windows hook has let the row go. A build
without the function row has no Service relay for it, so there that selection
waits as `WaitingForRelease`.

The Windows-hook role touches no hardware, sends no Service request and
installs no driver. It owns only its own A/D low-level hook. The driver
backend subscribes only the exact model's owned A/D set on the already
installed, admitted RzCommon driver, and clears only its own evidenced hooks.
Both are under AGENTS.md architecture rule 6 ("SnapTap and function row").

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
  driver-journal reader the function row and SnapTap share (managed
  `DriverOwnershipJournalReader`), and `input_owner.rs`, the transfer flags
  each key owner publishes for the other.
- `tools/openblade-windows-host/src/session_native/input_release.rs`: whether
  every input is up on the user's desktop, for the driver backend and the
  function row; `live_process.rs`: whether the process a driver record names
  still runs.
- `rust/crates/openblade-platform-windows/src/snap_tap/profile.rs` and
  `driver/` (feature `snap-tap-driver`): the exact-model driver profiles, the
  RzCommon hook codec (`protocol`), its closed request set over an injected
  device file (`transport`), one subscription's hook ownership (`session`),
  and the worker's parts: the A/D priority processor (`priority`), the
  Raw Input delivery tracker and feed (`delivery`), the target and stop
  gate on every submission (`output`), the shared progress record
  (`progress`), the supervisor's owned-hook reconciliation (`restore`) and,
  on Windows only, the overlapped device file and named mutation gate
  (`native`).
- `tools/openblade-windows-host/src/session_native/keyboard_driver/`: the
  model's RzCommon endpoint admission over an injected device and package
  snapshot, the driver worker (`worker`, managed `SnapTapDriverLoop` with its
  input processor, delivery monitor and function-row context) over an
  injected machine, clock and supervisor link, the supervisor
  (`supervisor`, managed `SnapTapDriverSupervisor` with
  `RazerKeyboardOwnedHookEvidence`) over an injected machine, worker
  launcher, store, clock and status publisher, and the production snapshot
  supplier (`supplier`), which reads SetupAPI, the registry and the process
  list and binds each package through `driver_trust::package`. The Agent's
  coordinator (`coordinator`, managed `SnapTapProcessCoordinator` for
  `RazerDriver`) decides over injected helpers and surroundings, with the
  helper arguments (`arguments`) and the preference union (`preference`).
  With `agent-snap-tap-driver-v1`: the named events, kill-on-close job,
  contained launch, shared progress record, parent check and mutexes
  (`process`), the device file bound to fresh admissions (`device`), the
  status writer (`publish`), and, outside tests, the Windows machines and
  Raw Input sink (`system`), the helper and worker entry (`host`) and the
  Agent role (`role`).
- `tools/openblade-windows-host/src/session_native/session_display.rs`: this
  session's display state from its power-setting notification (managed
  `WindowsSessionDisplayStateSource`), shared by the driver supervisor, its
  worker and the
  [lighting suppression role](windows-native-agent-lighting-policy.md).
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
  An unclean retirement keeps the marker and adds the native member `Latched`,
  which managed ignores. The latched marker is written to a file beside it and
  swapped in whole, so a latch never leaves one that cannot be read. An empty or
  partial marker refuses after a Windows restart too, as in managed.
- **Status.** `%LOCALAPPDATA%\OpenBlade\snap-tap-status-{session}.json` is
  written byte for byte as managed `SnapTapStatusStore` writes it, through a
  temporary file and an atomic replace, from a writer thread that keeps one
  pending status and drops older ones. The hook thread never touches a file.

## Standby and the session display

A resume in Modern Standby can arrive with the screen still off, where a
worker's file writes can stall past its watchdog. With the Razer driver, the
supervisor and its worker therefore each register for the session display
state and wait for it, for SnapTap and the function row alike, as managed does
([SnapTap](snap-tap.md)). Dimmed counts as on. A state Windows has not
reported yet is neither on nor off.

- **Launch.** The supervisor registers before it owns a journal. Before every
  launch attempt it waits until the display is on and publishes `Paused`,
  outside the worker watchdog and the rearm budget. A stop during the wait
  closes the journal and launches nothing. The worker's start time is taken
  after the wait, so an older status or evidence is never taken for its own.
- **Hook setup.** The worker waits for its own first notification with
  heartbeats. An off display ends it with the clean pause before any hook. The
  display is checked again right before each hook and the subscription is
  submitted.
- **Rearm.** After an exit, the next worker also needs the display on.
- **Working subscription.** A display that turns off later does not end it.
- **Ownership record.** Recording an owned hook after its readback gets the
  same 10-second heartbeat budget as a device admission. Driver requests keep
  the input budget.
- **Killed worker.** One killed for a stall has 6 seconds more to prove its
  exit, so its hooks can still be cleaned up. A requested stop does not wait
  longer, and a worker is killed once.

## Not part of this stage

- Physical validation of the native hook and of the driver backend: callback
  and SendInput order, typematic takeover, session and desktop transitions,
  the driver subscription, its cleanup and the helper and worker lifetimes.
- A real display notification in the helper or the worker, and a Modern
  Standby cycle with the driver selected.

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
- The driver-journal guard reads `snaptap-driver-ownership.json` as managed
  `AllowsWindowsBackend` does: a journal that excludes SnapTap or comes from
  a strictly earlier boot admits the hook, and one of this boot, or one it
  cannot read, refuses it. With `agent-snap-tap-driver-v1` the role also
  waits while the driver coordinator holds A/D or left them in recovery
  (managed `canStartChild`); without it there is no coordinator to wait for.
- The journal reader refuses some journals managed binds, none of which the
  managed writer produces: a repeated member, of which managed keeps the
  last; a `CreatedAt` without an offset, which managed reads as local time,
  or with only a date, minutes but no seconds, an hour-only offset, eight
  fraction digits or a bare fraction point; and invalid UTF-8 or a lone
  surrogate escape in a member managed skips. A journal reads as absent only
  for `ERROR_FILE_NOT_FOUND` and `ERROR_PATH_NOT_FOUND`, as .NET's
  `FileNotFound` and `DirectoryNotFound`; an unreachable share or drive
  refuses. The ownership marker's reader treats a missing file the same way.
- A marker `HelperStartedAt` without an offset is refused as unreadable;
  managed reads it as local time.
- The boot identity comes from the kernel boot time
  (`NtQuerySystemInformation`), truncated to microseconds as the WMI
  `LastBootUpTime` managed reads is. Like managed's, it moves with a clock
  change: after a step forward, a journal of this boot reads as one from an
  earlier boot, and after a step back the reverse. The port keeps managed's
  behavior here.
- Failures carry the Win32 error code only, without .NET exception fields,
  and two reasons have native names: `WorkerPanicked` and the hook callback
  failure.
- The worker hands its terminal status to the coordinator directly instead of
  the coordinator reading the status file back.

The driver worker differs from managed `SnapTapDriverLoop` here:

- Its failures carry no admission snapshot or package causes in their
  context: an admission refusal names its reason with stage `Capture` or
  `Evaluate`. Delivery and desktop failures keep managed's context text.
- It drives the function row through the shared domain processor with the
  admitted device; a changed device reads as not ready, and the stop drain
  ends on it.
- Its final cleanup drops the device file instead of sending a close; the
  session's own stop sends the one close, as managed `Dispose` after `Stop`.
- Its priority processor ports managed `SnapTapPriorityCore` on its own
  instead of sharing the Windows-hook policy, whose native shape differs.

The driver supervisor (`keyboard_driver::supervisor`) differs in:

- It reports no `DriverMissing` (exit 5): the native admission has no
  installer-setup inspection, so that failure is `DriverSetupRequired`'s
  `Unavailable` (exit 3), as the worker already reports it.
- It drops managed's stall trace (`TraceStall`, the worker-progress
  context of a heartbeat timeout): the native Agent has no trace log, and
  managed never decides recovery from it.
- Its failures skip `DiagnosticFailure.LimitDetails`: every native text
  is a fixed name or count, with nothing to redact or truncate.
- It reads its worker's final status only in the shape this binary writes
  (`Status::decode`); any other document is a lost status, which the
  supervisor already handles as no status. A latch rewrite writes the
  journal's `CreatedAt` in UTC, where managed keeps its original offset;
  only the instant is compared.
- Owned-hook evidence binds strictly: a record missing a member is invalid,
  where managed binds it and then fails its validation, with the same
  outcome.
- A failed evidence rewrite before a clear stops reconciliation as
  `Unrestored::Record` (managed's recorder throws), so the clear is never
  submitted.

The Agent's driver coordinator and the helper and worker modes differ in:

- In a build without the function row, whose worker builds no context for
  it (`coordinator::ROW_CONTEXT`), a function-row launch waits as
  `WaitingForRelease`, so no helper starts whose exit could hold the row
  in recovery. SnapTap selected on the driver beside it waits too, as one
  helper serves both.
- A launch records its keys in its `InputOwner` flags before it asks the
  gate, and withdraws them when refused; managed asks `canStartChild` first.
  The function row's Windows hook registers each run in `RowHooks` before
  it reads those flags, so one of the two always sees the other. A
  supervision failure between the claim and the helper's start withdraws
  the claim at shutdown.
- A waiting launch claims and withdraws its keys on every pass. Another
  owner that reads the flags in between sees the driver holding the keys: a
  function-row hook run notes it and retries a second later, and the
  Windows-hook SnapTap waits for its next pass. Only an owner that wants the
  same keys while a driver launch for them waits, as during a preference
  change, can see this, and its next read heals it. Asking the gate before
  the claim, as managed does, would avoid it but break the handshake above.
- The function row's keys transfer only once no Windows-hook run may own
  them: a registered run counts until it retired cleanly with no key held, or
  was settled after uncertain output
  ([Function row](windows-native-agent-function-row.md#after-a-run-that-failed)).
  Managed also transfers from an active, idle source, whose one hook then
  stops intercepting per key; the native run keeps its row policy for its
  lifetime and retires when the preference leaves the hook.
- `OwnershipChanged` reaches the function row as `InputOwner` change
  counts. The native guard reads the journals fresh for every install, so a
  confirmed cleanup refreshes it by ending the backoff of an ownership
  refusal, and any change notes the next refusal again, which stands in
  for managed's function-row status republication (the native role
  publishes no Tray function-row status).
- At the Agent's stop the helper gets four seconds to end, not the ten-second
  stop timeout, so the role retires before the installed relaunch gives up
  on the Agent. A helper still running then ends on the Agent's exit, which
  its parent check observes. A union change's stop wait ends at the Agent's
  stop as well and leaves the helper to that retirement.
- The helper and worker do not watch the Agent's shutdown event, which
  managed opens and holds: the native Agent reads an existing event as
  another Agent of the session, so a handle held while an old helper cleans
  up would make a relaunched Agent exit. The Agent's stop reaches the helper
  as its stop event, and the helper's stop reaches the worker the same way;
  each also stops when its parent exits.
- A worker that started outside its job and was not seen to end fails every
  later launch of that supervisor with the first launch's error, where
  managed retries: it would pass the next worker's start gate. The refusal
  lasts for the rest of that supervisor's life, so its launch retries and
  rearm backoff run out and it reports `Failed` about 45 seconds later.
  The escaped worker still stops on the supervisor's stop or exit.
- The helper and worker restrict their DLL search to System32 first, as the
  THX helper does.
- A failed exit wait reads as a helper still running, so the coordinator has
  no `ExitObservationFailed` path: a helper that does not end within the
  stop timeout is `StopTimedOut`.
- The selection is the polled preference the Windows-hook role reads.
- The helper's `UnsupportedModel` write for the function row marks its
  status writer failed when it fails, where managed's exception ends the run.
- The helper and worker do not report a failed display unregistration, where
  managed throws from its `Dispose`: each registration is released as its
  process ends.
- The supervisor does not read its worker's progress record; it creates the
  record for the worker's diagnostics only.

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

The driver contract's tests replay `snap-tap-driver-vectors.txt` and
`snap-tap-driver-journal-vectors.txt`, recorded by
`SnapTapDriverNativeVectorTests` and `SnapTapDriverJournalNativeVectorTests`
from the managed classes. The platform crate replays the codec and session
rows (`cargo test --locked -p openblade-platform-windows --features
snap-tap-driver snap_tap`), and the Agent tests replay the journal and
admission rows.

`snap-tap-driver-worker-vectors.txt`, recorded by
`SnapTapDriverWorkerNativeVectorTests`, holds the worker's rows: the input
processor, delivery tracker, output gate and progress record, which the
platform crate replays, and the setup, pause, release, failure and stop
decisions, which the Agent replays before running the worker over a scripted
driver, desktop and supervisor. No test opens the RzCommon device, enumerates
devices or creates the mutation gate.

`function-row-driver-context-vectors.txt`, recorded by
`FunctionRowDriverContextNativeVectorTests` from the managed
`FunctionRowDriverContext`, its action guard and stop outcome, the driver
Fn reads of `WindowsReactiveKeyboardSource` and
`WindowsFunctionRowOwnershipTracker`, holds the context's readiness,
failure, Fn-read, stop and description rows and the tracker's registrations,
and every sequence of up to four reports, resets, invalidations and stroke
reads over the RZ09-0484's `SynapseFnLayerInputState`. The Agent replays
them (`context`, `input_owner` and `row::tests::blade18` filters) and runs
the worker over the real context with simulated parts. The driver rows of
`fn-input-reset-vectors.json` record what the managed
`ServiceReactiveLightingLoop` gives that row for a RZ09-0484 (its admission,
primary mode and Fn resets), which the Agent's relayed status replays.
`snap-tap-driver-coordinator-vectors.txt` also records the coordinator's
`OwnershipChanged` events and the function row's union changes.

`snap-tap-driver-supervisor-vectors.txt`, recorded by
`SnapTapDriverSupervisorNativeVectorTests` from the managed supervisor and
owned-hook evidence, holds the supervisor's rows: heartbeat budgets, the
rearm budget, backoff and wait, the wait for the display, the proof of a
killed worker's exit, clean pauses and matching failures, the stop outcome,
journal discard, retry and start rules, published failures, admission exit
codes, journal and evidence bytes and latch, evidence validation and the
terminated-owner read. The Agent replays them (`supervisor` filter), then runs
whole supervisor runs over a simulated machine, hook table, store, clock and
worker processes: crashes, aborts,
hangs past the stop wait, late exits after a kill, a display that is off or
not reported, unrequested exits, failed launches, a supervisor
terminated mid-cleanup, journal write failures, changed hook ownership, an
exhausted budget, clean pauses, explicit retry and admission failures.

`snap-tap-driver-coordinator-vectors.txt`, recorded by
`SnapTapDriverCoordinatorNativeVectorTests` from the managed coordinator
with the Agent's driver wiring, holds the coordinator's rows: the preference
union, Off generations, the terminal-status match by id and start time, the
helper arguments and whole traces over scripted helpers, gates and failed
writes. The Agent replays them (`keyboard_driver::coordinator`).

With `agent-snap-tap-driver-v1` the `keyboard_driver::process` tests
exercise the job, events, progress record, parent check and mutexes with
private names, and start only inert copies of the test binary; nothing
starts the helper or worker modes, opens a device, installs a hook or
registers Raw Input:

```powershell
cargo test --locked --bin openblade-windows-agent-candidate --features agent-snap-tap-driver-v1 keyboard_driver
```

## Driver slices

Ported:

1. Shared driver-journal reader and ownership coordination between the
   SnapTap and function-row roles, which their guards and coordinators use,
   and the keyboard-driver status files.
2. Driver protocol and admission: the exact-model profiles, which the
   Windows-hook admission uses, and the RzCommon hook codec, hook-session
   ordering and endpoint admission over package trust evidence.
3. Driver worker: the priority core over driver packets, delivery tracking,
   the function-row context, desktop and focus pauses, the progress record,
   stop and cleanup, the supervisor's owned-hook reconciliation, and the
   Windows device file, mutation gate and snapshot supplier.

4. Driver supervisor core: one run over an injected machine, worker
   launcher, store, clock and status publisher, with the journals and owner
   evidence in managed bytes, terminated-owner recovery, explicit retry,
   reconciliation only after a proven worker exit, the latch before an
   uncertain exit's cleanup, and the rule-6 rearm budget, backoff and
   release gates, which failed launches share. An exit it did not request
   is a failure even with code 0. An abort leaves no status, so it reads
   as an `UnexpectedExit` that claims no submission and takes the ordinary
   backoff rather than the five quiet seconds after a reported or observed
   possible submission, as managed does after `RazerSnapTapNativeIo`'s
   `FailFast`. It is still an uncertain exit: the journal latches before
   its cleanup, and the rearm budget and the released-input and console
   gates apply.

   It keeps managed's topology: the Agent's coordinator starts one helper
   process, the supervisor, which runs one worker process at a time in a
   kill-on-close job. Rule 6 binds recovery to an identified supervisor
   and its own worker, and the journal identifies the helper process by id
   and creation time, so a worker thread inside the helper or the Agent
   would lose the proof of exit that reconciliation waits for; no managed
   or rule-6 reason calls for another shape.

5. The supervisor's Windows parts and the entry points
   (`agent-snap-tap-driver-v1`): the kill-on-close job and a launch that
   ends a child it could not contain, the heartbeat, progress window, start
   and stop events and the progress record, the parent and same-user check, the
   backend and pair mutexes before any journal read, the real machines with
   an unsubscribed guardian per purpose whose device file re-admits the
   endpoint before every write, released input read as
   `input_release::all_released` with the input desktop before and after the key
   scan, the worker's link, status writer and Raw Input delivery monitor,
   and the helper and worker modes, which run before the Agent's origin is
   acquired. The worker is passed the features the Agent requested before
   admission.
6. The Agent's driver coordinator: the SnapTap and function-row union as one
   helper, an Off generation on any union change, the admission-only latch
   for exits 3, 5, 6 and 7 without a submission, the `retry` argument after
   an Off generation, the ten-second stop, the helper's terminal status
   matched by id and start time, and its `InputOwner` flags, which the
   function-row `JournalGuard` and the Windows-hook coordinator's
   `gated_by` read.

Remaining:

7. The function row's driver selection through it. Done: the context's
   decisions (`keyboard_driver::context`) over injected parts, which the
   worker tests run; the key transfer (`coordinator::transfer_gate` over
   `RowHooks`, with the launch's claim before the gate); and the
   `OwnershipChanged` refresh of the function row's guard and notices.

   Also done: the worker's Service relay (`keyboard_driver::relay`). The
   worker talks to no Service. It sends typed function-row requests to the
   Agent, which makes the Service calls through its own `Origin`-backed
   authority and returns typed results, so no argument-scoped origin role
   exists and `arguments_admitted` is unchanged:

   - Topology: the worker connects to the Agent directly. The helper
     between them holds no relay, so each end of the one channel has one
     owner. The Agent starts a relay for each helper it launches with the
     function row, right after the launch, and drops it with the helper.
   - Pipe: `\\.\pipe\OpenBlade.FunctionRow.DriverRelay.v1.<agent>.<helper>`,
     created by the Agent as its first instance under the one-SID DACL,
     one instance at a time, inside the relay thread's own runtime. A
     relay that cannot start, or whose thread panics, records
     `Unavailable`. The helper argument grammar is pinned by the
     managed vectors, so no nonce rides it: the pipe name binds the helper
     generation, and a fresh random nonce per connection rides the Agent's
     hello and every later frame.
   - Peers: the Agent accepts only its helper's own worker (Toolhelp
     parent equal to the helper, started no earlier than it, same session,
     image and user as the Agent, and the client token's session, user and
     logon) before it writes a byte. The worker, opening at identification
     level, accepts only the server whose process is its helper's parent,
     started no later than the helper, with the same session, image and
     user. The Agent holds its helper's process open for the relay's life,
     and the worker its Agent's for the connection's; the worker is
     checked against the helper by start time instead.
   - Messages, closed and at most 32 bytes: the Agent's hello, status
     (sequenced, pushed every 500 ms, leased for 1 s by the worker) and
     reply (`Answered(status)`, `Refused`, `NotSent`, `Uncertain`,
     `Denied`, or a panel answer: `Changed(level)`, `Unchanged`,
     `NotApplied`); the worker's request names the exact device and one of
     keyboard brightness down/up, display usage released/held down/up, or
     a panel step down/up, flagged when it starts a press. Wire version 2
     added the panel step, its answer and the status's panel-step flag;
     version 3 the Fn resets and the status's RZ09-0484 row admission
     (below). A reply of the other kind for its request ends the connection as
     malformed, and the request is `Uncertain`.
   - RZ09-0484: the status names this model although the Windows hook
     never serves it. Its row admission is the default Fn layer's own
     (`fn_input_reset::Resets::admitted`, managed
     `IsBlade18FnInputAdmitted`) with `FunctionKeyPrimary` among the
     Service's host-managed laptop controls. The Service reports no
     primary mode for this model, so the Agent takes the active power
     source's profile's, as managed does, and function keys without one.
     Its display brightness HID usage is never offered: managed's transport
     admits only the RZ09-0581's and RZ09-0528's driver stacks. So F8 and F9
     take the panel step there.
   - Fn resets: every status frame carries how often the Agent has reset
     its Fn input (managed `ResetFunctionPInput`: a status whose model,
     control access, power source or admission changed, a reconnect and a
     failed status stream), counted under the same lock as the status. A
     reset is pushed at once rather than with the next period, with or
     without a status left. The worker compares counts, so a missed frame
     cannot hide a reset.
   - Admission: a request for another device or an operation the Agent's
     current status does not offer is `Denied` unsent, with two
     exceptions. The release the Agent owes is admitted without the usage
     flag and with no status at all, as managed and the hook send every
     release and the Service takes `Released` before its device checks;
     only a status naming another device denies it, and it stays owed. A
     release that is not owed keeps the usage gate. A panel step needs the
     exact device only, so a withdrawn route answers `NotApplied` rather
     than latching the worker.
   - Panel step: the Agent runs it through the Display endpoint's
     brightness route as the hook's executor does
     (`display_brightness::KeyEffects::relayed`): the flagged first step
     of a press starts it afresh, a confirmed change shows the Tray OSD, and
     a refused or doubtful step answers `NotApplied`, records its notice
     and halts that press's repeats. Its status offers the step when the
     hook would perform the display keys itself: built with
     `agent-display-brightness-write-v1` and with the route published.
     Without the brightness write it never offers it and answers
     `NotApplied`. The worker never opens WMI.
   - Bounds: the worker's queue holds one request; a full queue answers
     `NotSent` with nothing written. The Agent serves one request at a
     time, and a duplicated or replayed sequence, a stale nonce or a
     malformed frame ends the connection unanswered.
   - Loss: a request whose write fails or whose reply does not arrive is
     `Uncertain` on the worker and is never replayed; the connection is
     gone, so later requests answer `NotSent`; the pump (below) latches its
     action guard on either. On the Agent, a display brightness press
     that may have been applied and was not released is owed: when the
     connection ends for any reason, the Agent sends `Released` unless its
     current status names another device, and once more if it is still owed
     when the relay ends with no connection open, as at a stop between
     workers or a failed accept. The release
     classification is the Windows hook's (`service::display_usage`), as
     managed's executor: an applied release clears the debt; one the
     Service blocked, one never sent, and one a status naming another
     device holds back stay owed and are tried again at the next settle;
     one that may have
     been submitted is never sent again. A stop ends a connection even
     while a write waits on a worker that stopped reading.
   - Ambiguity latch: an outcome that leaves a submission in doubt (no
     verified reply, a refusal, or a display brightness answer the hook
     counts as possibly submitted) latches the Agent's endpoint and is
     recorded. From then on it denies every request, on this and every
     later connection of the helper generation, except the release it
     still owes, which is managed's neutralization after a press in doubt.
     Nothing clears it within the helper generation, including a worker
     the helper restarts; only the next helper, which the coordinator
     launches under its own launch and recovery rules, gets a new
     endpoint. The latch is recorded when it is set. A panel step never
     latches it, as in the hook: the Display endpoint's recovery record
     holds a step in doubt, and whatever writes the brightness next reads
     the display first.
   - Stop and retirement: after a stop, the relay's port withdraws every
     request not yet written except a release, and lets one exchange run:
     the one in flight, or else the settle's release. A later send is
     `NotSent`, so the debt stays owed and is recorded. Dropping the
     helper's relay waits for its thread up to one such exchange's connect
     budget and stop grace and a second more (3.25 s). A thread that
     outlives that is retired and starts no further exchange; one already
     running still ends within its own budgets.
   - Panel step bound: a relayed step waits at most four seconds for the
     display operation gate (`RELAYED_GATE_WAIT`), polling it on the
     step's own thread, and a stop ends that wait at once; past either it
     answers `NotApplied` with nothing recorded or submitted, and it takes
     no turn later. Its resolving read, write and reply read then run within the
     brightness worker's own limits, so the whole step ends within
     `RELAYED_STEP_LIMIT` (about fourteen seconds), which a compile-time check
     keeps under the worker's sixteen-second reply wait. The Windows hook's
     step still waits for the gate as managed's does. After a stop, a step
     not yet submitted submits nothing; one already in its write runs out
     those limits, about eight seconds, which can outlast the relay's
     3.25 s wait, so a stop can retire the relay while that step finishes.
     The Agent pushes no status while it serves a request, so a step longer
     than the one-second lease lapses the worker's lease: until the next
     status, new presses of the function row pass through as plain keys,
     and a held key's release still goes out. A Fn reset during a request
     likewise follows its reply, so an earlier Fn press can still count
     until then, for at most what is left of that lease.
   - Retirement: the coordinator drops a helper's relay with the helper.
     At the Agent's stop it first waits up to four seconds for the helper
     (`RETIRE_WAIT`), and dropping the relay can then add up to 3.25 s. The
     role's own retirement bound (`RETIRE`, 7.75 s) covers both, and stays
     under the ten seconds the installed relaunch waits for the Agent to
     exit. Compile-time checks keep both.

   The worker's function row (`keyboard_driver::row`), which
   `WorkerMachine::function_row` now builds in a build with the function
   row, composes managed `FunctionRowDriverContext`'s parts for
   `context::Context`:

   - Pump: managed `FunctionRowInputPump` (`row::queue`: sixteen edges, a
     repeat dropped when full, a press refused, a release making room or
     collapsing the queue into a reset, a reset preferred over any edge,
     and a close whose final reset replaces whatever was queued) on its
     own thread (`row::pump`), so the input loop never waits on the relay
     or `SendInput`. Each edge and reset runs through the action guard. Its
     stop closes the queue and waits `STOP_STEP_BOUND`; a thread still
     running keeps its relay handle for the final release. As in managed,
     a release that finds the full queue holding an earlier release and a
     re-press of its key removes them all, so a press of that key already
     in flight keeps no release until the next reset.
   - Actions: managed `FunctionRowActionExecutor` (`row::actions`) over the
     platform crate's `Executor`, the one port of its decisions the
     Windows hook's worker runs too, with the hook's reply classification
     (`service::keyboard_brightness`, `service::display_usage`,
     `media::outcome`) and the relay outcome mapping the Agent's endpoint
     shares (`relay::reply`). The media keys, Project and Print Screen are
     injected here; the keyboard brightness steps and the RZ09-0581's
     display-brightness usage go through the relay. A display press the
     Service blocks, or one whose usage the status does not offer while it
     offers the panel step, takes the relay's panel step as managed's WMI
     fallback does: one step per press and per repeat, with the OSD shown
     by the Agent. A panel answer never fails the edge; a lost relay
     request (`NotSent`, `Uncertain`, `Denied`) does. Any effect that does
     not count as done fails the edge after the executor's own recovery,
     so the guard latches on `Uncertain`, `Denied`, `NotSent`, `Refused`, a
     Service answer the edge does not accept and refused input. Nothing is
     replayed: a release the relay may have written is never sent again.
     One it did not send, or that the Service answered Blocked, stays owed
     without failing the edge, and the pump asks for it again once a second,
     as the hook's worker does; only the final reset fails on it. What the
     run leaves, the hook's
     `Recovery::ReleaseLost` (a native usage whose release was not applied)
     and `Recovery::OutputUncertain` (a press, release or key sequence that
     may have been submitted unconfirmed) after the final reset keeps the
     context's stop from completing and is appended to its stop failure
     (`; ReleaseLost`, `; OutputUncertain`).
   - Observer (`row::observer`): the relay's leased status, read only
     while its lease holds and only when it names the context's own
     device. The verified device is the last pushed status's, unfiltered so
     the worker sees a change, and kept after its lease lapses, as managed
     keeps its verified device across a failed status read; a status of
     none or the relay's end clears it. So the stop's drain still waits on
     a held key and Fn stays readable, while readiness and the performable
     keys still need the leased status. A relay that ended other than by
     the context's own stop faults the observation. The pump performs the
     injected keys and what that status serves (`effects::performable`,
     `effects::served`), and the display keys when it offers the panel
     step.
     On the RZ09-0581 and RZ09-0528 Fn is the shared report-4 observation
     (`function_key`, decoded by `special_keys::fn_report`) from one
     subscription of the process's Raw Input sink that names only that
     device's internal keyboard; it starts released. A moved count of the
     Agent's Fn resets assumes it released again as the status arrives, on
     the relay's thread and before that status is readable, and the next
     report 4 wins (managed `ResetFunctionKeyKnowledge`), so a missed
     release cannot stick. A second subscription
     of the same sink feeds the delivery check every real keyboard's
     packets with the sink's caught-up mark after them
     (`reactive_input::watch_keyboards_caught_up`, managed
     `ObserveKeyboardInputCaughtUp`: after each dispatched message with no
     Raw Input left queued), so the worker keeps the process's one
     registration. Either subscription ending or failing to open ends the
     Fn source. The observer's stop leaves the sink on its own thread
     within the step's bound.
   - The RZ09-0484's Fn (`row::blade18`, managed
     `SynapseFnLayerInputState` as the driver reads it): the domain
     `FnSource` over a subscription of the same sink that names every
     profiled laptop keyboard. It starts unknown. The sink's thread owns
     it: each packet first applies the Agent's pending resets and the
     last pushed row admission, then binds the first report-4 collection
     of exactly this model at its exact length; a second one is ambiguous
     until the next reset, and another profiled keyboard's report, a wrong
     length on the bound collection, a failed packet, a device change and a
     session change forget Fn. It publishes one atomic word with a serial,
     so a stroke takes no lock and allocates nothing: it reads the word,
     then checks the leased admission, that this session is the console's
     and that the bound collection's device name is still this model's
     keyboard (one `GetRawInputDeviceInfoW` query into a stack buffer),
     and answers only if neither the word nor the reset count moved
     meanwhile. A refused check forgets that Fn, never a newer one. An
     unknown Fn, a pending reset and a lapsed lease pass keys through.

   Deviations from managed in the worker's function row:

   - A panel step the Agent's route refuses or leaves in doubt does not
     fail the edge or latch the guard, as in the Windows hook; it halts
     that press's repeats, and the Display endpoint holds the doubt.
     Managed's WMI exception fails the edge and latches the guard.
   - The executor never resends a release that may have been submitted,
     as the Windows hook's does; managed keeps the route and sends
     `Released` again at the key-up and at the reset. The executor also
     neutralizes a refresh of a held press that may have been applied,
     which managed leaves to that key-up or reset.
   - A key's release that was certainly not submitted stays owed and does
     not latch the guard, as in the Windows hook; managed latches on it.
     A refresh of the held usage that was not submitted keeps the hold and
     does not latch the guard either; managed latches on it too.
   - The keyboard and display brightness keys are performable only while
     the leased status says the Service takes them, or for the display
     keys that the Agent can step the panel; managed sends every request
     and lets the Service refuse it.
   - The release the Agent owes is held back while its status names
     another device; managed sends every release.
   - Failures carry the relay's outcome as the inner type
     (`RelayUncertain`, `RelayDenied`, `RelayNotSent`, `RelayRefused`,
     `NotApplied`, `InputRefused`, `InputPartial`) under managed's
     `InvalidOperationException`, not a .NET exception type.
   - On the RZ09-0484, a lapsed lease hides Fn without forgetting it, as
     managed has no lease and every report meanwhile is still observed; a
     packet's admission is the last pushed status's, lapsed or not; a
     packet of a keyboard outside the profile catalog does not apply a
     pending reset, though every stroke read honors it; a session change
     resets the source, where managed's stroke read alone refuses it; and
     the local session is the active console one, without managed's
     remote-protocol query.
   - The primary mode's profile fallback serves the RZ09-0484 only. For the
     other two models an absent mode stays unknown and passes keys through.
   - A keyboard packet whose device name cannot be read is not fed to the
     delivery check; managed counts any packet with a device handle.

   Remaining, in order, before the product switch:

   - A hook run that may still have its hook installed, or that ended with a
     swallowed key held, counts in `RowHooks` for the Agent's lifetime, as in
     managed's tracker, so a later driver selection of the row waits until
     the Agent restarts. A run that only left uncertain output counts until
     every key is released.
   - Both package readers still refuse `agent-snap-tap-driver-v1`. The
     function row is admitted there with the rest of it.
   - Live Windows validation. These parts run only in a build with both
     features and have so far run only through their seams: the context's
     Raw Input subscriptions and the device-name query of a stroke read
     (`row::windows`), its injected keys, the Agent's launch of a helper
     with the row and that helper's relay over a real second process, and
     the subscribed F1-F12 strokes of the installed driver.
