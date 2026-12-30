# Native Agent function row

The managed Session Agent turns the RZ09-0581 and RZ09-0528 function row into
media, brightness and Project keys while the Service confirms keyboard Driver
mode (`WindowsReactiveKeyboardSource` with `FunctionRowKeyboardHookProcessor`).
The native Agent candidate runs the Windows-hook backend of that role, with the
keyboard's Fn reports, when it is built with `agent-function-row-v1`. The feature is off by default. Its build
records the marker `session-function-row-v1`, and both package readers refuse
an image that carries the feature or the marker by name until a packaging stage
admits it.

Every action of the row has managed's effect (see [Effects](#effects)): the
media, Project and Print Screen keys inject managed's key sequences, and the
keyboard and display brightness keys send the two typed Service requests
managed sends, `stepKeyboardBrightness` and `setDisplayBrightnessHidUsage`.
The display brightness keys fall back to WMI only in a build that also selects
`agent-display-brightness-write-v1`.

The same hook runs the shared Synapse default Fn layer on every catalogued
model, before the row's policy, as managed's one hook runs
`Blade18DefaultFnInputState` before `FunctionRowKeyboardHookProcessor` (see
[Default Fn layer](#default-fn-layer)).

AGENTS.md architecture rule 1 still holds: the Service alone owns Driver mode,
and the Agent consumes its confirmed status. Any unknown status passes every key
through.

## What the build contains

| Layer | Owns |
| --- | --- |
| `openblade-domain::function_row` | The hook policy: admission of a new press, latching, repeats and missed-edge recovery. |
| `openblade-domain::default_fn_layer` | The layer's catalog, key assignment, latch, exclusive-keyboard topology and hook-health correlation. |
| `openblade-platform-windows::function_row_hook` | The `WH_KEYBOARD_LL` adapter, its two expiring admission words (row and layer), the bounded action queue and the action worker. |
| `function_row_hook/layer.rs`, `function_row_hook/topology.rs` | The layer's Raw Input feed, its run in the hook, and the Win32 exclusive-keyboard check. |
| `openblade-domain::special_keys::fn_report` | The one decoder of the keyboard's Fn report. |
| `session_native/function_key.rs` | The Agent's one Fn observer and its Raw Input subscription, shared with the special keys. |
| `session_native/function_row/admission.rs` | Verified status and Fn to the hook's two observations, with expiry and invalidation. |
| `session_native/function_row/preference.rs` | The per-user backend preference. |
| `session_native/function_row/ownership.rs` | The Razer-driver journal guard. |
| `session_native/function_row/host.rs` | The hook and worker threads, their retirement and the proof required before installing again. |
| `session_native/function_row/status.rs` | What the Tray's function-row status says, and when it is written. |
| `session_native/keyboard_status.rs` | The status file format and its atomic write, shared with SnapTap. |
| `session_native/function_row/effects.rs` | The action effects, and which actions can be performed now. |
| `session_native/function_row/media.rs` | The media, Project and Print Screen key sequences, and the layer's navigation keys and touchpad toggle. |
| `openblade-platform-windows::key_input` | One `SendInput` call per sequence, with managed's flags, and how a short count is read. |
| `session_native/function_row/service.rs` | The two Service requests, their exchange and what each reply means. |
| `session_native/function_row/display_brightness.rs` | The display brightness keys and the Tray brightness OSD. |
| `session_native/function_row/refresh.rs` | Fn+R's queue, its worker and what cancels it. |
| `session_native/display_query/refresh_cycle.rs` | One refresh-rate cycle: the read, the choice and the write. |
| `session_native/display_query/display_port.rs` | The Display endpoint's route to its brightness and refresh-rate writes. |
| `openblade-platform-windows::tray_message` | One registered Tray window message and its broadcast post. |
| `openblade_windows_host::session_events` | The managed Tray message names and the performance notification encoding. |
| `session_native/function_row.rs` | The role lifetime and the admission renewal. |

The installed monitor hands every status update to the admission in the same
status watcher as the other roles, and runs the role and the Fn observer as
supervised features.

## Status

The admission reads three status members, all only while `deviceVerified` is
true, as managed `ServiceReactiveLightingLoop.ObserveStatus` does:

- `firmware.modelNumber` must be exactly `RZ09-0581` or `RZ09-0528`, the two
  models `FunctionRowKeyboardHookProcessor` serves
  (`RazerBladeFunctionRowMediaInput.SupportsDevice`). Managed also classifies
  RZ09-0484, RZ09-0530 and RZ09-0529; this role refuses them, so they project
  to no device and the row's policy passes every key through. Their function
  row is the default Fn layer's, with its own Fn reports (see
  [Default Fn layer](#default-fn-layer)). Only the Razer driver's worker
  serves the RZ09-0484's row, from the status this admission relays
  ([SnapTap](windows-native-agent-snap-tap.md), driver slice 7).
- `keyboardDriverModeActive` is Active for `true`, Inactive for `false`, and
  Unknown for `null`, an absent member or any other JSON value. Only Active
  lets a new press be intercepted.
- `functionKeyPrimary` is FunctionKeys for `0` and MultimediaKeys for `1`;
  anything else is unknown. Each verified status replaces the last mode, so a
  status without one makes the mode unknown again and keys pass through.
  Managed keeps the last mode it read when neither the status nor its profile
  fallback names one; native's choice is the pass-through direction.

An unverified status makes all three unknown. A reconnect, a failed origin
check or a stale status (older than the two-second status budget) invalidates
the admission at once, before the error ends the status watcher.

## Admission and expiry

The hook reads one packed atomic word holding the observation and its expiry,
and never takes a lock. Each verified status publishes it until that status
stops being fresh, two seconds (the status budget) after it arrived. While the
role runs, a 500 ms tick re-verifies the Agent's origin and extends the expiry
to one second after the tick. After a suspend the tick runs once on resume,
not once for every period missed.

Freshness is therefore a lease on the open subscription, not a limit on the
status's age. The Service sends no heartbeat, so a quiet subscription's last
status may be minutes old and still current; managed assumes the same and
keeps the last status while its subscription stays open. If the runtime
stalls, the renewal stops and the admission expires one second after the last
renewal or two seconds after the last status, whichever is later.

The idle subscription checks its Service generation and pipe peer every
500 ms. A failed read is reported as a reconnect, which invalidates the
admission at once. A changed generation or peer ends the status watcher
instead; the role stops with it, and its stop invalidates the admission. Stop
always invalidates the admission before the supervisor can see it and retire
the hook.

## Hook lifetime

The supervisor installs the hook only when all of these hold, rechecked for
each install:

- the per-user preference selects WindowsHook;
- no Razer-driver owner may hold the function row (see
  [Ownership](#ownership));
- the Agent's session is the active console session;
- a fresh, verified status names RZ09-0581 or RZ09-0528.

A later unknown status does not remove the hook; it passes keys through, as the
managed hook stays installed. Driver mode gates which presses the hook may
admit, not whether it is installed.

The first press of each key after every run start passes through, including
the start of a run the supervisor recreated. The run did not see that key go
down, so it treats the first down as a press that may have started before it
and keeps that press's repeats and release paired with it. A reinstall within
a run keeps what the run saw, and an edge the hook missed that Raw Input
reports for the row's own keyboard updates it: after a missed release the
next press is new, and a missed down's repeats pass with its press.
A swallowed press stays latched until its release: Windows never sets the
async key-down bit for a key a low-level hook swallowed, so its repeats look
like fresh downs (managed `PrepareKeyDown`). Only a passed-through key's
fresh down ends its latch and chooses again.

A preference change or stop retires the hook. The admission drops the backend
first, so no new press is admitted. Then the hook drains held keys for at most
250 ms, which stays below the 300 ms `LowLevelHooksTimeout`, unhooks, and the
worker resets. Another hook is installed only after the previous run retired
cleanly (`HookControl::retired_cleanly`) or was settled (see
[After a run that failed](#after-a-run-that-failed)). A stop waits at
most 8.5 seconds for the threads, and a Service that never answers does not
lengthen that.

After the supervisor decides to install, the hook thread waits for the action
worker to acquire its Service generation, for at most two seconds, and only
then installs the hook. Until then no hook exists, so every key reaches Windows
unsuppressed; that pass-through window is up to two seconds after each install
and ends sooner when the worker is ready. The hook reads its startup admission
after the wait, so nothing is suppressed before the Fn state and the admission
are known. The supervisor is not blocked by the wait: a stop or a preference
change during it cancels the install.

### After a run that failed

Managed re-creates its keyboard source one second after any fault, without a
bound. It keeps the row blocked only when the hook may still be installed or a
swallowed key was held at the end (`WindowsFunctionRowOwnershipTracker`). A
failed action never ends managed's hook. Its `FunctionRowHookRecovery` handles
one other case, an edge the hook missed, which the native hook ports (see
[Default Fn layer](#default-fn-layer)). The native supervisor follows the same
rules, with bounded retries:

| The run ended with | What follows |
| --- | --- |
| Nothing left, and no fault, a refused start or a lost hook (`HookLost`, `Replace`) | A fresh run after one second. |
| Nothing left, and a failed install or a failed message loop | A fresh run after one second, at most three in ten seconds. |
| Its hook gone and no swallowed key held, but output it could not confirm | The row stays off until the backoff ended and Windows reports every key and mouse button up on the user's desktop. Then it is settled and a fresh run starts, at most three in ten seconds. |
| An unhook Windows did not confirm, a swallowed key still held, a hook thread that panicked, or another hook in the slot | No other hook until the Agent restarts. |

Settling frees the in-process slot and the row's registration
(`HookControl::settle_released`). It sends nothing, and the fresh run knows
nothing of the old request, so an uncertain request is never repeated. The
released inputs show that no injected key was left down. They do not show a
display brightness usage whose release was lost: the Service may still hold it.
Its state is absolute, so the next press and release of a brightness key replace
it, as in managed, whose hook goes on after the same failure.

A run that must retire because of uncertain output, and was not asked to stop,
waits for every key it swallowed that the user still holds. This covers the Fn
layer's F-row keys as well. Its action worker ends at once and releases what it
still holds down. Every new press passes meanwhile, so the Tray's status reads
`Paused`; managed's hook runs on and stays `Armed`.

The hook sees no release on the secure desktop or in a disconnected session, so
such a key stays latched. As in managed, whose hook also keeps the latch, it
ends when the user presses and releases that key once more; that press is
swallowed. A stop, a lost hook or a lost worker ends the wait within 250 ms, and
a key still held then keeps the row off until the Agent restarts.

## Fn

The policy needs Fn: in multimedia mode a key is the media layer with Fn up and
the F-key layer with Fn down, and the reverse in function-key mode. Managed's
Windows-hook backend reads the two-state `performanceFunctionKeyPressed` of
`WindowsReactiveKeyboardSource` (:122, passed to the hook at :762), which
`RazerBladeSpecialKeyRawHidInput.TryCreateTrigger` updates in `ProcessHid`. It
starts released, keeps its value across a report too short to read, and is
never reset. `FunctionKeyObservation`, beside it in `ProcessHid`, is the
Razer-driver backend's observer (`FunctionRowDriverContext`).

Native deliberately gives the Windows hook the stricter observer,
`FunctionKeyObservation`'s rules, because a hook that suppresses a key on a
stale Fn takes the key from the user: an Fn transition hidden in an unreadable
report or a failed packet leaves Fn unknown, so every key passes through
until the next readable report. The native Agent has one Fn observer,
`session_native/function_key.rs`, which the function row and the special keys
both read:

- It is one more subscriber of the platform crate's shared Raw Input sink
  (`watch_input` with `Interest::KEYS_AND_HID`), which keeps one registration
  for the process. It classifies devices as the special keys do
  (`KeyboardModel::from_device_path`, the `&MI_01` collection of 02E0 or
  02C6).
- It decodes only through `special_keys::fn_report`: a report with id `04`
  from RZ09-0581 or RZ09-0528 sets Fn, held when any byte after the id is
  `0A` or `0B` (`SynapseRazerKeyReport.IsFunctionHeld`: report 4 is an
  unordered snapshot of held keys; the sink keeps the first 64 bytes of a
  report, as managed `ProcessHid` copies, and the decoder refuses longer). A
  function report shorter than three bytes makes Fn unknown, and an empty
  report or another id changes nothing, as `FunctionKeyObservation.Observe`
  does.
- A subscription starts with Fn released (managed's initial state). A failed
  packet makes Fn unknown (`Invalidate`). A device that arrived or left is a
  source reset and releases Fn (`ResetFunctionPInput`, `AssumeReleased`).
- It runs while a reader wants Fn: the function row while its hook is
  selected, the special keys while their sink is wanted. A subscription that
  cannot start or ends is reported once (`FunctionKeyNotice`) and started
  again after one second; meanwhile, and whenever no subscription runs, Fn is
  unknown.
- Every change is handed to the admission at once, so the hook's packed word
  carries it like any other observation member. Fn is assumed released where
  managed runs `ResetFunctionPInput` (`openblade_domain::fn_input_reset`,
  shared with the performance shortcuts): when the control access or the
  power source changed, when the default Fn layer's input admission or the
  model's Fn-layer profile changed, on an unverified status, when a
  Driver-mode model leaves confirmed Driver mode, and on a reconnect or a
  failed status (`InvalidateBlade18FnInput`). Later statuses that do not
  confirm Driver mode reset nothing, as managed then passes
  `resetInput: false`.

Two further choices differ from managed's observer:

- A session change and a resume release Fn. Managed's keyboard source has no
  session notification and keeps its last value.
- Managed decodes the Fn report and decides the hook edge on one thread, in
  report order. Native reads the report on the Raw Input sink's worker and
  decides the edge on the hook thread, so a key pressed within the same
  instant as Fn can be decided against the previous Fn state. The hook's
  first-press and latching rules still pair each press with its repeats and
  release.

## Default Fn layer

Managed `WindowsReactiveKeyboardSource` runs the shared Synapse default Fn
layer (`Blade18DefaultFnInputState`, catalog `SynapseDefaultFnLayerCatalog`)
in the same low-level hook, before `FunctionRowKeyboardHookProcessor`. The
native hook does the same, in the same order, on every one of the 25
catalogued models:

- **Admission.** The status's verified model selects the layer's profile
  (`SynapseDefaultFnLayerCatalog.Find`). A Blade 15 Studio Edition SKU
  (`RZ09-03135`) has none, as `RazerBladeModelCatalog.Find` names no model for
  it; the domain catalog's copy of that prefix list is pinned to the model
  inventory. The layer is admitted as
  `ReadBlade18Admission` admits it: the status admits Fn input
  (`fn_input_reset`'s `admitted`, managed `blade18FnInputAdmitted`) and, on
  RZ09-0581 and RZ09-0528, where Driver mode owns the row, Driver mode is
  confirmed. Fn+F1-F12 reach the layer only with the Windows hook selected
  (`AllowsBlade18DefaultFunctionRow`); the navigation keys and Fn+P, Fn+R and
  Fn+T reach it on every backend. The layer's word expires with the row's
  lease and is invalidated with it.
- **Installation.** The supervisor installs the hook while a fresh status
  names a catalogued model, whatever the backend preference. A run owns the
  function row only with the Windows hook selected and no Razer-driver owner
  holding it; otherwise it serves the layer's other keys alone, and once the
  row is free it is handed over to a run that owns it. Both need the active
  console session.
- **Fn.** The layer reads its own Fn from the profiled laptop keyboard's
  report 4 (key byte `0x0A` or `0x0B`) through the shared Raw Input sink,
  bound to the one collection that reports it. A second collection makes Fn
  ambiguous and releases it; a device change clears that. A lost packet,
  an ended sink, a device or session change, and managed's
  `ResetFunctionPInput` release Fn and cancel the layer's pending presses.
  Unknown or ambiguous Fn passes the key through.
- **Exclusive keyboard.** Before swallowing a press the hook checks, as
  managed's does in its hook, that the profiled laptop keyboard is the only
  keyboard on a local session (`HasExclusiveDefaultFnLayerKeyboard`), over
  `GetRawInputDeviceList` and the device's ancestry. The check is bounded: one
  device list allocated per run, at most 16 ancestors per keyboard, and up to
  32 classes cached. A shared keyboard cancels the delivered presses.
- **Latch.** Each press is latched with its repeats and release, as
  `ProcessBlade18KeyboardInput` and `ConfirmBlade18Input` do. P, R and T act on
  release; the navigation keys send the named key on press and repeat. A down
  is a new press unless Windows already holds the key (`GetAsyncKeyState`,
  read in the hook as managed reads it), so the first press after a start
  acts. A stop waits for the release of a delivered Fn+F1-F12 press, whose
  action holds output; the other keys owe nothing.
- **Hook health.** An edge of the laptop keyboard that the hook did not see,
  seen in its Raw Input packet, reinstalls the hook (managed's hook-health
  correlation, `LowLevelKeyboardHookHealthTracker`): a missed release acts, and
  a missed press passes the rest of its press and resets a delivered one. On
  RZ09-0581 and RZ09-0528 a missed F-row edge also reconciles the row
  (`FunctionRowHookRecovery`): a missed down passes the rest of its press,
  and a missed release delivers the release its suppressed press owes. A
  packet stamped no later than the hook's latest
  install was typed before that hook existed, so it is reconciled but
  reinstalls nothing. A feed that cannot start is recorded
  (`LayerInputUnavailable`); Fn then stays unknown and every key passes.
- **Actions.** Fn+F1-F12 go through the row's executor, so the models
  without Driver mode get the same effects. The navigation keys send Page Up,
  Home, Page Down, End and Insert, and Fn+T sends `Ctrl+Win+F24`
  (`WindowsBladeTouchpadController`). Fn+P queues the performance shortcut
  (`FunctionP`) when the Agent is also built with
  `agent-performance-shortcut-v1`; otherwise it passes through. A reset
  cancels a pending Fn+P (`CancelPendingPerformanceShortcut`). Fn+R cycles
  the refresh rate when the Agent is also built with
  `agent-display-refresh-write-v1` (see [Refresh rate](#refresh-rate)).

`tools/openblade-windows-host/tests/data/default-fn-layer-vectors.json` is
recorded by `DefaultFnLayerNativeVectorTests`. Its catalog rows are keyed by
USB product, because RZ09-0238 names two profiles. The domain tests replay it, the
platform test `the_recorded_latch_vectors_replay_through_the_hook` replays the
latch rows through the hook, and the Agent test
`the_recorded_layer_catalog_reaches_the_hook_through_the_status` replays the
catalog through a verified status.

Native differs from managed here:

- **Local session.** The session is read when the run is admitted and again
  after a session or device change, off the hook thread
  (`active_console`); managed queries WTS in the hook.
- **Bounded reinstall.** A run reinstalls the hook at most three times in ten
  seconds; past that it retires as `HookLost`, and the supervisor starts a
  fresh run after one second, as managed re-creates a failed source. Managed
  reinstalls without a bound. A failed install is retried within the same
  bound; managed retries it every second.
- **Lost hook with a held row key.** A run that loses its hook (`HookLost`)
  while it still owes a swallowed row key's release ends with that key held, so
  the supervisor installs no other hook until the Agent restarts rather than
  guess what became of the release. The key's own release reaches Windows
  without the hook, so no key stays down. Managed, which reinstalls without
  a bound, has no such boundary.
- **Health records.** A reinstall keeps the records of edges the old hook
  saw, so their Raw Input packets still in flight do not read as missed.
  Managed clears them when it reinstalls.
- **Removed hook handle.** Unhooking a handle Windows already removed
  (`ERROR_INVALID_HOOK_HANDLE`) counts as unhooked, at a reinstall and at
  the end of a run. Managed fails the reinstall.
- **Row first press.** The row's Fn+F1-F12 decide whether a down is a new
  press from the keys the run saw released (`released_keys`), not from
  `GetAsyncKeyState`, so the first press of each row key after every run
  start passes through. Managed reads `GetAsyncKeyState` for the row as for
  the layer. The row's rule predates the layer and is physically validated.
- **Diagnostics.** A refused navigation key or touchpad toggle is not
  recorded; the row's `ActionNotApplied` names row actions only.
- **Fn+P cancel.** Every reset cancels a pending Fn+P, as managed's does when
  a layer profile exists. Without the function-row role nothing queues one.

## Refresh rate

Fn+R moves the internal display to its next fixed refresh rate, as managed
`Blade18FnActionExecutor.CycleRefreshRateAsync` does. It works with either
function-row backend, because the default Fn layer's own keys do, on every
model whose layer has the shortcut.

- One read of the internal display gives the fixed options in their offered
  order. The option after the current one is requested, and the last wraps to
  the first. Dynamic options are skipped, and a dynamic or unclassified current
  rate starts at the first fixed one. With fewer than two fixed options nothing
  happens.
- There is no on-screen display and no retry, as in managed. A failure is only
  recorded, once per run of the same one, with the reason of a refused press.
- A press queues on its own worker (`refresh.rs`): sixteen at most, run in
  order, and a press that finds the queue full is dropped and recorded
  (`BoundedEnumActionPump`). Neither the hook nor the row's action worker
  waits for a display change.
- A queued press runs only while the latest status still admits the layer and
  its shortcut. Managed's `ResetFunctionPInput` (a status that withdraws the
  input, a reconnect, a failed read, a suspend or a resume) and a stop drop
  the queued presses and cancel the running one. A cancel counts until the submission; a submitted
  change always runs to its readback.
- A remote session passes the key through in the hook, as for the layer's
  other keys. With another keyboard connected the key passes through too and
  the press still acts once, from the laptop keyboard's own Raw Input packet
  (`TryCreatePassThroughFnShortcut`), as Fn+P and Fn+T do.

The change goes through the Display endpoint's own refresh-rate write
(`DisplayPort::cycle_refresh`), so the Agent keeps one owner for display
writes: the same option classification, `SDC_VALIDATE`, write fence (topology,
Origin, session and power generation) immediately before the one `SDC_APPLY`,
and confirming readback as `setRefreshRate`. While the endpoint publishes no
route the hook passes Fn+R through. The role's end does not wait for a
submitted change; the endpoint's withdrawal of its route does, for up to eight
seconds before the drain.

Like a display brightness step, and as managed, which writes through the
`DisplayProfileApplier` and not the `DisplayAutomationCoordinator`, a cycle is
not a manual operation. It sets no manual hold, keeps automation's baseline,
ownership and pause, cancels no transition and waits for a running one at the
display operation gate. The next transition applies its own target over it.

Native differs from managed here:

- **One turn at the gate.** The read and the write hold the display operation
  gate together. Managed takes it for each, so another operation may run
  between them.
- **Admission.** The press is admitted by the latest verified status and the
  Agent's trusted power context, both of which follow the open subscription.
  Managed asks the Service for its status once more.
- **Recorded step.** The checkpoint carries the step while it may submit, so
  a crash during it leaves an unconfirmed change after the restart. A press
  whose step cannot be recorded is refused and pauses nothing. With no power
  source on record and none confirmed, the key is refused, as a brightness
  step is.
- **Unconfirmed change.** A change that may have been submitted without
  confirmation leaves the refresh rate in doubt, and nothing else: automation
  stays scheduled, held or paused exactly as without the press, as in managed.
  Whatever writes the refresh rate next (a press, a transition, or the Tray's
  own change) first reads the display once, under the same turn at the display
  operation gate, and then goes on as a new request from the state it read
  (`write::read_step_doubt`). A read that does not observe the refresh rate
  resolves nothing, and nothing is submitted: a press and a Tray change are
  refused, and a transition ends as over an unavailable display, after its one
  retry, with no setting of its profile written and automation not paused.
  A profile dropped this way is not applied when the display reads again; the
  next power or application change applies the one then due. Managed writes
  again without that read, so with brightness in doubt and unreadable it would
  still apply the profile's refresh rate and HDR.
- **What that read resolves.** Only the doubt a function-row step left in a
  field about to be written. The doubt of a manual write or a transition, and
  any pause or hold, stays for an explicit read, as opening the Tray's Display
  page makes.
- **Restart.** The checkpoint names a step's doubt in members managed ignores
  (`FunctionRowStepRefreshRate`, `FunctionRowStepBrightness`,
  `FunctionRowStepPause`), so all of this holds after a restart too. For
  managed the record also shows a pause and the uncertain field, so managed
  waits for its explicit read. A record without the members (from managed, or
  from an earlier native build), a doubt already on record when the step began,
  the fields of a transition the restart cut short and an unreadable checkpoint
  wait for an explicit read. When the step's result could not be saved, the
  record still shows the step, which costs the restarted Agent one read.
- **Moved power source.** A confirmed change stays confirmed when the power
  source changes before it ends. Managed traces that change as stale; it
  records nothing either way.
- **Suspend.** The reset runs in the session power relay's own suspend and
  resume notification, as managed's does, and waits for nothing. Managed also
  withdraws the layer's input until the next status, where native keeps the
  latest status's admission. Managed drops the queued row keys too
  (`functionRowInputPump.Reset`); a native F1-F12 press queued behind a
  running action acts after the resume. A build without
  `agent-session-power-relay-v1` resets at the status or reconnect that
  follows.

`tools/openblade-windows-host/tests/data/refresh-cycle-vectors.json` is
recorded by `Blade18FnActionExecutorTests.NativeRefreshCycleVectors`, which
also verifies it: fifteen display states and power sources with the option the
managed executor writes. The Agent test
`refresh_cycle::the_managed_executor_s_recorded_cycles_match` replays them. To
regenerate, set `OPENBLADE_REGENERATE_NATIVE_REFRESH_CYCLE_VECTORS` to the data
directory and run the managed test.

## Preference

The backend is the `functionRowBackend` member of
`%LOCALAPPDATA%\OpenBlade\preferences.json`, read as managed
`UiPreferenceStore.LoadInputPreferencesAsync` and
`KeyboardInputBackendJsonConverter` read it: a missing file or member is
WindowsHook, the file is bounded at 1 MiB and may start with a BOM, every
`UiInputPreferences` member must bind, and members match ignoring ordinal case,
the last of a repeated member standing. The shared preference read (`session_native/ui_preferences`) binds the file
against the `UiPreferences` schema `UiPreferenceNativeSchemaTests` records
from the managed serializer options, and `UiPreferenceNativeVectorTests` pins
it to both managed reads over more than 2,000 files
(`tests/data/ui-preference-vectors.json`). A string is read as `Enum.TryParse(ignoreCase: true)`
reads it: leading white space is skipped, text starting with a digit or sign is
one integer with optional trailing ASCII white space, and anything else is
comma-joined names. A number must be a 32-bit integer. A failed read keeps the
last value. The `preference` vectors pin 68 values. These choices differ from
managed:

- Before the first successful read the backend is unknown, so no hook is
  installed. Managed starts at WindowsHook.
- The file is polled every second by its length and write time. Managed also
  watches the directory.

## Ownership

The native guard (`function_row/ownership.rs`) follows managed
`WindowsFunctionRowOwnershipGuard`. A Razer-driver coordinator's flags come
first: while its worker holds the row, or its uncertain exit left the row in
recovery, the hook waits (managed `CanTransferFunctionRowOwnership`); the
coordinator is built with `agent-snap-tap-driver-v1`. A run that may own
the row registers in `RowHooks` before it reads those flags, and counts
until it retired cleanly or was settled, so the coordinator never takes a row
the hook holds; the coordinator's ownership changes end the backoff of an ownership
refusal and note the next refusal again
([SnapTap](windows-native-agent-snap-tap.md#deviations-from-managed)).
A row the Razer driver serves also waits for the session display after a
standby, in the driver supervisor and its worker
([SnapTap](windows-native-agent-snap-tap.md#standby-and-the-session-display));
the Windows hook does not read the display.
Then the shared reader reads
`function-row-driver-ownership.json` and `snaptap-driver-ownership.json`,
which can hold a combined or legacy session, as managed
`AllowsWindowsBackend` does: a journal that excludes the function row or comes
from a strictly earlier Windows boot admits the hook, and one of this boot, or
one that cannot be read, refuses it. The reader refuses a few journal forms
managed binds; [SnapTap](windows-native-agent-snap-tap.md#deviations-from-managed)
lists them. The guard never changes or deletes a journal. Ownership is also
bounded by:

- the [sign-in lease](windows-native-agent-sign-in-lease.md), which admits one
  Agent per sign-in, managed or native, so no managed hook runs beside this one;
- the in-process hook slot, which refuses a second hook with `AlreadyOwned`;
- the clean retirement or the settlement before any reinstall.

The display brightness keys cannot double-post. Their WMI route exists only while
the native Display endpoint serves the managed Display pipe
(`OpenBlade.Session.Display.v1.<suffix>`), which the lease holds. A managed
Agent must own that same pipe before it starts, so it never posts beside the
native one.

## Function-row status

While the preference selects the Windows hook, the role writes
`%LOCALAPPDATA%\OpenBlade\function-row-status-{session}.json`, the file the
managed Tray reads, as managed `PublishWindowsFunctionRowStatus` and
`FunctionRowWindowsTransferStatus` do. It has managed's envelope, member order
and encoding, the backend `WindowsHook` and the Agent's process id:

| State | When |
| --- | --- |
| `WaitingForRelease` | The Razer-driver worker holds the row. |
| `RecoveryRequired` | The worker's uncertain exit left the row in recovery (`TransferInput`), or a journal may own the row or cannot be read (`InspectStartup`). |
| `Off` | The default Fn layer serves Fn+F1-F12: its own keys work, and the saved primary mode does not apply. |
| `Armed` | The hook is installed for the row on RZ09-0581 or RZ09-0528, Driver mode is active and the primary mode is known. |
| `Paused` | Anything else, and always once the run was asked to stop. |

- **When.** The supervisor evaluates the status after every Service status,
  when a hook run installs its hook or ends, and when the driver coordinator's ownership
  or the preference changes, and writes it only when it differs from the last
  one. An ownership or preference change forgets the last one, because the
  driver owner may have written the file since. A reconnect alone changes
  nothing. Its thread is neither the hook's nor the status watcher's, so a
  slow disk delays no key; the file follows within one supervisor step (100
  milliseconds).
- **Retirement.** The stopping Agent writes `Paused`. After a crash the Tray
  reads the dead process id as `Paused`. With the Razer driver selected the
  role writes nothing: that backend's coordinator owns the file
  ([SnapTap](windows-native-agent-snap-tap.md)), and the Tray ignores a status
  of a backend that is not selected.
- **Failure.** A failed write is recorded once as `StatusNotWritten` and tried
  again every second. Managed waits for its next evaluation. The file is
  written beside the target and replaced, so a reader never sees half of it.

The states tell what the native hook does, which differs from managed in
four places. No hook is installed while the session is not the active console,
without an admitted status, or after an unclean retirement that is not settled,
so the status is `Paused` there. So is a run that waits for a held key after a
failure ([After a run that failed](#after-a-run-that-failed)). A status without a
primary mode reads `Paused` on the row's own models, where managed keeps the last
mode. And between a layer-only run and the run that takes the row over after a
driver owner released it, the file may read `Paused` for the one-second backoff. Nothing is written before the preference
was read once; managed starts from its default. An unreadable journal's
exception text is not in the file, only its reason. When the worker's recovery
and a journal both hold the row, the failure names the worker's.

## Effects

Managed `FunctionRowActionExecutor` sends the media keys, Win+P and Print
Screen through `SendInput`, steps keyboard brightness and holds the
display-brightness usage through Service commands, and falls back to WMI
brightness with the Tray OSD. The native role does each the same way
(`effects.rs`). Its pump goes on after a failure, as managed's does: an
action that did not take effect reports `Unsupported` and records one
`ActionNotApplied` diagnostic per run of the same failure, and nothing is
retried or replayed.

Only output this hook run is left owning and cannot resolve retires the run
uncleanly (`PossiblySubmitted`). The next run waits until every input is
released ([After a run that failed](#after-a-run-that-failed)):

- a sequence `SendInput` inserted only in part, which may have left a key down
  with no release;
- a display usage whose release may have been sent without confirmation, or
  whose release was never confirmed by the end of the run (the hold the
  executor still records).

Doubt that another owner latches does not retire the run. The Service owns a
written request it may have applied, and the Display endpoint's recovery
record owns a WMI step it may have submitted.

### Injected keys

Managed `WindowsSpecialKeyInputSender` taps one virtual key for each media
action (`SendMediaAction`) and sends Project and Print Screen as the shortcuts
`Win+P` and `PrintScreen` (`SendKeyboardShortcut`): modifiers down, the key
down and up, the modifiers up in reverse. `media.rs` names the same keys
(Mute 0xAD, Volume Down 0xAE, Volume Up 0xAF, Previous 0xB1, Play/Pause 0xB3,
Next 0xB0, Win 0x5B with P 0x50, Print Screen 0x2C), and `key_input` sends
each sequence in one `SendInput` call with managed's inputs: scan code, time
and extra information zero, and `KEYEVENTF_EXTENDEDKEY` only for managed's
`IsExtendedKey` range.

- Windows marks every injected input `LLKHF_INJECTED`. The function-row hook
  and the special-key hook skip such input, and the function-row hook routes
  only F1 to F12, so an injected key never comes back as an admitted press.
- Managed throws unless Windows inserts the whole sequence. Nothing inserted
  submitted nothing: `Unsupported`. Part of a sequence may have left a key
  down with no release: `PossiblySubmitted`, and the rest is never sent.

### Service requests

`service.rs` sends each request on the action worker's thread over the
Agent's report channel to the installed Service, with the Service generation
acquired when the hook run starts (the hook starts routing once it is, or
after two seconds), a fresh request id, and the same peer
verification and reply bound (eleven seconds plus one frame) as the other
Agent requests. The Service keeps the HID handle and its own per-write
admission; the Agent opens no device.

- **Keyboard brightness.** `stepKeyboardBrightness` with direction Decrease
  (0) or Increase (1) and lifetime `UntilPowerSourceChange` (0), as
  `AdjustKeyboardBrightnessAsync` sends it. Stored and Applied confirm it, as
  managed `EnsureAccepted` does. Any other outcome ends the step with its
  notice and the run goes on: a step leaves nothing held, and the Service
  latches its own doubt about a write it may have made.
- **Display brightness usage.** `setDisplayBrightnessHidUsage` with Increment
  (0x6F), Decrement (0x70) or Released (0). As in
  `ExecuteDisplayBrightnessAsync`, only Applied holds or releases the usage,
  a repeat refreshes the held usage, and Blocked on a press takes the WMI
  route. A press is sent only while the latest verified status reports
  `displayBrightnessHidAvailability` Available; otherwise it takes the WMI
  route without a request. A held usage is refreshed and released whatever
  the status says. As in managed, a Razer app, a screen lock or an
  unread laptop-control record refuses a press but not a release, and so does
  a Service that found an unclean end and only recovers. Two things refuse a
  release as well, as in managed: the caller's session is no longer the
  console session, or the Fan Stop guardian owns the hardware. The Service
  otherwise sends the release its own press owes at once. A release left over
  from an earlier Service process waits only until the new one may write at
  all, so it is Blocked while that Service is still being verified.

What a request came to is decided from where its exchange stopped:

| Reply | Keyboard brightness | Display press | Display release |
| --- | --- | --- | --- |
| Stored | Confirmed | possibly held | possibly sent |
| Applied | Confirmed | held | released |
| Blocked | ended | WMI route | still owed |
| Failed | ended, may be applied | possibly held | possibly sent |
| Refused (`success: false`) | ended, may be applied | possibly held | possibly sent |
| Not sent (no verified peer, connect failure, stopping run) | ended, not applied | ended, not applied | still owed |
| Written without a verified reply | ended, may be applied | possibly held | possibly sent |

"Ended" reports `Unsupported` and the run goes on; "may be applied" is the
Service's doubt to resolve, and the Agent never resends the step. A possibly
held usage is released at once, as managed
`TryNeutralizeIndeterminatePressAsync` does, and the run goes on once that
release is confirmed. A refresh that may have been applied is neutralized the
same way, but the usage it refreshed was already held, so that release is owed
whether or not the refresh took effect. A release that was not sent stays
owed to the key's release, and its repeats refresh nothing meanwhile.
A refresh that was not sent, or that the Service blocked, changes nothing: as
in managed's hook, the run goes on and the key's release is still sent.
If the key's own release is not sent either, or the Service answers Blocked,
as a Service that has just restarted may, the run keeps the hold and goes on.
It asks again once a second (`executor::RELEASE_RETRY`), before any key still
queued by then, until the Service releases the usage. Until then a brightness
press asks for the release first and does nothing while that is refused. The
other keys work. The run's own reset asks once more; if that is not sent
either, the run ends with output it could not confirm. Managed's hook goes on after the same answer but
does not ask again.
A possibly sent release is never sent again, and retires the run. A stopping
run withdraws a press or a keyboard step before its write, but still sends a
release.

### Display brightness

Without `agent-display-brightness-write-v1` a press the Service does not take
reports `Unsupported`, never `NotSubmitted`, so the executor selects no WMI
route.

With it, the build cfg `openblade_function_row_brightness` gives the display
keys managed's WMI fallback. A press the Service blocks, or that the status
does not offer to it, and every repeat of that press take the WMI route:

- One step moves ten points and selects the nearest supported level, as
  managed `WmiDisplayBrightnessController.SelectAdjacentLevel` does
  (`brightness::select_level`). At either end of the range nothing is
  submitted and nothing is shown.
- The step uses the Display endpoint's brightness write, not a second WMI
  writer: the same `BrightnessOwner` worker, write gate, recovery checkpoint,
  fresh power and fence admission, confirming readback and reply query as
  `setBrightness`. It holds the display operation gate (`write::step`), as
  every endpoint query and write does with or without display automation, so
  a step never overlaps another display operation.
- The step is not a manual operation. Managed steps outside
  `DisplayAutomationCoordinator`, so native records no manual hold, keeps
  automation's baseline, ownership, last source and pause, cancels no
  transition and waits for a running one at the gate. The next transition
  applies its own target over the step, as managed does. While the step may
  submit, the checkpoint records it, so a crash mid-step leaves an unconfirmed
  step after the restart.
- A confirmed step stays confirmed when the power context moves after its
  admission, as managed's step checks none. A source the step recorded but
  no longer matches is dropped where a record without a source is admitted.
- With no power source on record, a confirmed source becomes the record's
  source, as managed observation of that status records it. Under manual
  external power with no source on record, a record without a hold is not
  admitted, so the key is refused and nothing changes.
- The Display endpoint publishes its writer to the role through
  `DisplayPort` while the Agent holds the Display pipe, and withdraws it before
  draining the worker (`display_query::lifetime`). Without a published route
  the hook passes the key through, and a press admitted just before the
  withdrawal reports `Unsupported`. The endpoint sets its stop on every serving
  exit before the withdrawal, so a step that copied the route just before it
  is refused by the write fence, and the withdrawal waits up to eight seconds
  for such a step before the drain.

Two choices are stricter than managed, which checks neither:

- A key needs a trusted manual power context, as `setBrightness` does.
- A step that may have been submitted without confirmation leaves the
  brightness in doubt, as an unconfirmed Fn+R does the refresh rate
  ([Refresh rate](#refresh-rate)): automation goes on as without the key, and
  the next key, transition or Tray change of the brightness reads the display
  first. The next key steps from the level it read. An explicit read resolves
  the doubt as well. The action reports `Unsupported` and ends that press's
  repeats; the hook run goes on, because the checkpoint, not the hook, holds
  the doubt. A poisoned recovery or gate lock or a lost worker fails the step
  the same way, and every later write with it.

The rest follow managed:

- A failed step ends that press's repeats, as managed drops its route when the
  controller throws. The next press steps again. A step refused before any
  submission (a field in doubt, no trusted power, an unsaved record, a stale
  fence)
  reports `Unsupported`, so the hook run goes on as managed's pump does after
  the error. A step refused before its record reads no reply and writes no
  checkpoint.
- Typematic repeats are coalesced into the running action of the same key
  (`function_row_hook`), so a held key never fills the 32-slot queue while a
  step runs. A key held behind another key's slow action queues its repeats
  only while twelve slots stay free, one for each row key's release; the rest
  are dropped, as managed's full pump drops them, and carry no pairing
  obligation. A new press is admitted only while the slots left after its own
  still cover a release for every key then suppressed; otherwise it passes
  unsuppressed, as a key whose action cannot be performed does, so a release
  already owed is never dropped. The next repeat after the step queues the
  next step; managed's 16-slot pump queues repeats behind it and drops them
  when full, so the native rate is the same up to one typematic interval per
  step. Managed still runs the repeats it queued after the key is released, up
  to 16 more steps; native coalesces them, so at most the one repeat queued
  between two steps follows the release.
- Only a confirmed change shows the OSD, with the readback level. Failures are
  recorded once per run of repeated failures.

A no-op behind a suppressed key would swallow it, leaving neither the action
nor the key. So the policy suppresses a new press only when the build can
perform its action now (`Observation::performable`). `effects.rs` is the one
place that says which:

- the media, Project and Print Screen keys always;
- the keyboard brightness keys while the verified status reports
  `capabilities.supportsKeyboardBrightness`, which only a Service that serves
  `stepKeyboardBrightness` does;
- the display brightness keys while the status reports the usage Available,
  or, with the brightness write, while the Display endpoint publishes its
  route (`DisplayPort::watch` tells the admission of each publication and
  withdrawal).

A press admitted just before its action stops being performable still reaches
its effect, which reports `Unsupported` when it has no route.

## Tray notifications

Managed `SessionAgentEventEndpoint.Create` names two registered window
messages for the Tray: `OpenBlade.SessionAgent.DisplayBrightnessChanged.<suffix>`
and `OpenBlade.SessionAgent.PerformanceShortcutNotification.<suffix>`. The
suffix is the uppercase hex of the first 16 bytes of SHA-256 over the UTF-8
text `<user SID>|<session id>`, the same suffix the session pipes use.
`session_events` derives both names, and `pipe::session_pipe_path` now uses
the same function.

- **Brightness OSD.** The function row registers the brightness message from
  the process token's user and session, as managed `Program` does, and posts
  `PostMessage(HWND_BROADCAST, message, level, 0)` with the level 0 to 100.
  A failed registration is recorded and leaves the null OSD, as managed
  `CreateBestEffort` does. A failed post is recorded and never fails the
  action. A level above 100 is never posted; managed throws there, and no
  readback can produce one.
- **Performance shortcut.** `PerformanceSignal::encode` matches managed
  `PerformanceShortcutNotificationSignal.Encode`: the kind in the low byte and
  the preset plus one above it, with presets at or above 10 refused. Managed
  posts it for each queued press (`ServiceReactiveLightingLoop` through
  `QueuePerformanceShortcut`). The default Fn layer's Fn+P queues one when the
  Agent also has `agent-performance-shortcut-v1` (see
  [Default Fn layer](#default-fn-layer)).

`tools/openblade-windows-host/tests/data/session-event-vectors.json` is
recorded by `SessionAgentEventNativeVectorTests`, which also verifies it: four
endpoint rows and every kind with no preset, each preset, and refused presets.
To regenerate, set `OPENBLADE_REGENERATE_NATIVE_SESSION_EVENT_VECTORS` and run
the managed test.

## Managed parity vectors

`tools/openblade-windows-host/tests/data/function-row-hook-vectors.json` is
recorded by `ServiceReactiveLightingLoopTests.NativeFunctionRowVectors`, which
also verifies it:

- `cases` replay `FunctionRowKeyboardHookProcessor` (a hook edge) and
  `FunctionRowHookRecovery` (a Raw Input edge the hook missed). They cover every
  Driver-mode knowledge, backend, Fn state and primary mode, every key,
  RZ09-0528, RZ09-0484 and an unsupported device, latching, swallowed
  repeats that look fresh, a passed key that chooses again, and missed edges.
- `status` rows drive `ServiceReactiveLightingLoop` and record what its hook
  reads, beside the status members as the IPC codec writes them, including
  `keyboardDriverModeActive` true, false and null.
- `preference` rows hold one `functionRowBackend` value each and the backend
  `UiPreferenceStore` reads from a file holding only that member.
- `malformed` rows must be refused by every reader.

`tools/openblade-windows-host/tests/data/function-key-vectors.json` is
recorded by `FunctionKeyObservationNativeVectorTests`, which also verifies it:
fourteen step sequences for each managed device kind, each a Raw HID report,
`assumeReleased` or `invalidate` on a fresh `FunctionKeyObservation`, with
`Read()` after each step. The Agent test `function_key::tests::vectors`
replays them on the native observer, `assumeReleased` once as a device change
and once as a session change and `invalidate` as a failed packet. Native has
no device kind for RZ09-0530, RZ09-0529 or an unsupported keyboard, so those
rows are replayed as reports of a model without this Fn report; there are no
differences. To regenerate, set
`OPENBLADE_REGENERATE_NATIVE_FUNCTION_KEY_VECTORS` to the data directory and
run the managed test.

`tools/openblade-windows-host/tests/data/function-row-status-vectors.json` is
recorded by `ServiceReactiveLightingLoopTests.NativeFunctionRowStatusVectors`,
which also verifies it: sixteen step sequences of statuses, reconnects, an ended
source, backend changes, a real driver coordinator's hold and recovery, real
journals and a stop, with the bytes `SnapTapStatusStore` wrote after each step.
The Agent test `function_row::tests::status` drives the supervisor through
them. To regenerate, set
`OPENBLADE_REGENERATE_NATIVE_FUNCTION_ROW_STATUS_VECTORS` to the data directory
and run the managed test.

The domain test `function_row_vectors` replays the cases, and the Agent test
`function_row::tests::vectors` projects the status rows and parses the
preference rows. Native differs in two
cases, both listed in the domain test:

- `sequence/started-mid-press`: a first edge that Windows already reports as
  down may have reached the application before the hook started, so native
  passes the whole press.
- `fn/unknown`: managed's hook reads its two-state Fn
  (`performanceFunctionKeyPressed`), which is never unknown; native admits no
  press while Fn is unknown. Fn is unknown before the observer's first start,
  after a subscription that failed to open or ended until its retry one second
  later starts, after a short function report or a failed packet until the
  next readable one, and whenever no reader wants it.

To regenerate, set `OPENBLADE_REGENERATE_NATIVE_FUNCTION_ROW_VECTORS` to the
data directory and run the managed test.

## Not matched yet

- Driver mode from every native Service. Every publication, subscription
  refreshes included, carries the Service's `deviceVerified` and the Driver
  mode it last confirmed (`ReadSource::project_device`), so the row keeps
  working while the OpenBlade window is closed. The mode comes only from a
  Service built with the unadmitted read or ownership feature, and only for
  RZ09-0581. It is `null` once the read failed, is 15 seconds old or was made
  before a suspend, a session change or a lost device, and every key then
  passes through (see
  [Keyboard Driver mode](windows-rust-development-service.md#keyboard-driver-mode-read-only)
  and
  [Keyboard Driver mode ownership](windows-rust-development-service.md#keyboard-driver-mode-ownership)).
  With a native Service every key therefore always passes through on
  RZ09-0528.
- A press is not sent to a Service whose status does not report the display
  usage Available, so it takes the WMI route at once; managed asks and falls
  back on Blocked.
- The managed fallback from an absent `functionKeyPrimary` to the active
  profile's laptop behavior, which only the RZ09-0484's relayed driver row has.
  The recorded default profile does not exercise it.
- Live Windows validation of the installed hook.

## Known limits

- A run whose unhook Windows did not confirm, or that ended with a swallowed
  key held, keeps the row off, and from the Razer driver (`RowHooks`), until the
  Agent restarts, as in managed. A backend change while a function key is held
  longer than 250 ms ends a run that way.
- After uncertain output the row stays off while any key or mouse button reads
  as down. A key an incomplete `SendInput` left down clears when the user
  presses and releases it.
- No permanent retirement latch. A run that blocks further installs does so
  only for that supervisor. A stop withdraws every request not yet
  written except a release, and waits at most a quarter of a second for the
  reply to a written one: that request ends uncertain and is never sent again,
  and the hook's cleanup and the Up neutralization still run. A preference
  change retires the hook the same way, so a slow reply then also ends
  uncertain, and the row is freed once every input is released. The stop's
  bound, 8.5 seconds, covers the worst wait: a written press cut short, its neutralizing
  and key releases failing to connect, and the reset's written release cut
  short (three two-second connections and two quarter-second waits), plus two
  seconds for the drain, the unhook and the reset. That is under the ten
  seconds the installed relaunch waits for the Agent to exit. It bounds the
  waits, not every step: verifying the installed package before a request
  and priming the worker are synchronous and not cut short, and in a build
  with `agent-display-brightness-write-v1` a WMI brightness step already in
  flight is not either, because `canceled` is checked only before its
  submission. Beyond the bound the role returns
  `TimedOut` and abandons the supervisor thread, which ends when its OS calls
  return. The `canceled` store that withdraws requests is wiring between
  the stop and the worker, and the hook thread's wait for the worker's prime
  is wiring between the worker and the hook; only a live run exercises
  either. A later role run starts a new supervisor; the in-process hook slot
  still refuses a second hook while the first holds it.
- Idle cost. While the role runs, it re-verifies the origin every 500 ms and the
  supervisor wakes every 100 ms and checks the preference file's length and
  write time every second, even when no hook is installed.
