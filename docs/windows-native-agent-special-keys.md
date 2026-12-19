# Native Agent special keys

The managed Session Agent binds the five special keys (M1 to M5) to actions
(`SpecialKeyBindingSource`, `SpecialKeyActionExecutor`, the keyboard hook and
Raw Input observers). The native Agent candidate builds the first part of the
same role with `agent-special-keys-v1`: the per-user binding file, the
admission a status gives, a bounded press queue, the input stage that names a
press, and the typed Service requests a bound key sends. The feature is off by default. Its build records the marker
`session-special-keys-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker by name until a packaging stage admits
it (the `WindowsNativeEpochTests` row covers the managed reader). No stage
selects it yet.

The role sends only requests the native Service already serves:
`cyclePerformanceShortcut` (dedicated button) and
`applyOneShotLaptopControl` with `{control: 2, enabled}` (Gaming mode), after a
fresh `getStatus`. No IPC operation or field is new and no firmware command is
added. The Service owns the controller and applies the request (AGENTS.md
architecture rules 1 and 2); the Agent touches no hardware.

Native paths:

- `rust/crates/openblade-platform-windows/src/reactive_input.rs`: the shared
  keyboard Raw Input sink, and `special_key_hook.rs`: the low-level hook.
- `rust/crates/openblade-domain/src/special_keys.rs`: pure decisions, no
  allocation: the shortcut parser, the keyboard suppression latch, the Raw Input
  state and the two Raw HID decoders.
- `tools/openblade-windows-host/src/session_native/special_keys/`: the role.
  `bindings` reads the file, `source` keeps it current, `status` decodes the
  admission, `feed` is the press queue, `input` is the input stage, `plan`
  chooses the effect and `wire` writes the two requests.
- `tools/openblade-windows-host/tests/data/special-keys-vectors.json`: managed
  outputs recorded by `SpecialKeyActionExecutorTests.NativeVectors` (it runs the
  real managed code) and replayed by the domain and Agent tests.

## What this stage does

- **Bindings.** The role polls `%LOCALAPPDATA%\OpenBlade\preferences.json` once
  a second by length and write time and reads the `specialKeyBindings` member
  when it changes, as `UiPreferenceStore.LoadInputPreferencesAsync` does (BOM
  allowed, 1 MiB cap, every `UiInputPreferences` member must bind, member
  names ignoring ordinal case, slot and kind as `JsonStringEnumConverter`
  reads them, an undefined slot skipped, an undefined kind Default, the first
  element of a slot wins). The shared preference read
  (`session_native/ui_preferences`) binds the file against the schema
  `UiPreferenceNativeSchemaTests` records, pinned to the managed source read
  by `tests/data/ui-preference-vectors.json`. A missing file, a `null` member or no member is every slot Default.
  A failed read keeps the last bindings, is reported once, and retries after
  1 s, 2 s, 4 s and so on up to 30 s. The reader runs on a thread of its own;
  stopping the role waits at most 2 s for it and returns `TimedOut` when it is
  inside a read the disk has not answered, which then ends alone.
- **Admission.** A key is admitted only while the verified status names exactly
  RZ09-0581 or RZ09-0528, `capabilities.specialKeyBindingsAccess` is ReadWrite
  and `capabilities.writableSpecialKeySlots` holds the slot (managed
  `IsSpecialKeyInputAdmitted`). A native Service built with
  `service-special-key-bindings-v1` publishes ReadWrite and all five slots
  while its confirmed Driver mode is active ([Native Service special-key
  binding capability](windows-native-service-special-keys.md)); any other
  Service publishes `null` and `0`, so no key is admitted and every key passes
  through, which is the
  managed rule's own answer for that status. An unreadable, unverified or stale
  status withdraws the admission; the role reads each status first in the
  Agent's chain, so another role's error cannot skip that. A reconnect keeps
  the admission and forgets the queued presses.
- **Presses.** `Feed::press(slot)` is what a hook calls: a short lock, a bounded
  queue of 16, no wait on the executor. A press of a key the status does not
  admit is refused and the key passes through. A full queue refuses the press and
  the executor reports it once afterwards. The executor runs one press at a
  time, as the managed pump does; a stuck request delays later presses but
  never the caller.
- **Actions.** Cycle power mode (`cyclePerformanceShortcut`, source dedicated
  button) and toggle Gaming mode (fresh `getStatus`, then
  `applyOneShotLaptopControl` for the opposite value; nothing is written while the
  laptop does not report Gaming mode) are served. The defaults are M3 Gaming mode,
  M4 power mode, M1 and M2 nothing and M5 the microphone. A refusal (Blocked or
  Failed), a failed request or a dropped connection fails that press alone and is
  reported once while the same failure repeats.

## The input stage

`input` subscribes to the shared Raw Input sink and runs the hook, and ends in
`Feed::press` for a key that the status admits and a binding or the model
overrides. Nothing else queues a press.

- **One Raw Input sink.** Windows keeps one keyboard Raw Input registration per
  process, and `RIDEV_REMOVE` removes it for the whole process. The platform
  crate's `reactive_input` therefore serves several subscribers over one
  registration (see the reactive lighting guide). The special keys subscribe
  with `Interest::KEYS_AND_HID`, which adds managed's page-only Generic Desktop
  and Consumer registrations, so Raw HID reports reach the role, and the sink
  also carries each key's virtual key and message time. The sink's worker adds
  those two registrations when the first such subscriber joins and removes them
  when the last leaves, on a posted message and with no lock held, so no
  subscriber calls Raw Input registration itself; the keyboard registration is
  removed once, after the last subscriber of any kind has left. The role classifies a
  device with `KeyboardModel::from_device_path` (the `&MI_01` collection and the
  PID), which maps 02E0 to RZ09-0581 and 02C6 to RZ09-0528, as managed's
  `ClassifyPath` does for those two models. A report or a key of another model
  than the one the status admitted is dropped.
- **Fn.** Fn is the Agent's one Fn observer (`session_native/function_key.rs`,
  see [the function row guide](windows-native-agent-function-row.md#fn)),
  which the function row reads too. The role asks for it while its sink is
  wanted; the observer is its own subscriber of the shared sink, which hands
  each packet to every subscriber before the next, so a keyboard report is
  decided against an Fn that has seen every earlier report. The keyboard's
  function report sets Fn: held when any byte after the id is `0A` or `0B`,
  because report 4 is an unordered snapshot of held keys. A new
  subscription starts with Fn released. A function report shorter than three
  bytes or a packet that failed to read makes Fn unknown until the next
  readable function report; a keyboard report, an empty report or another id
  never changes it. A device that arrived or left, a session change (lock,
  unlock, console or remote connect or disconnect) and a resume from sleep
  release Fn. A device change is reported only when the device is one the role
  names (the internal keyboard collections), not for every mouse or headset. A
  failed packet and a device change keep the held keys, as managed does; a
  session change and the end of the sink forget them and the swallow latches,
  because a key can go up on another desktop or while the machine sleeps. The
  sink's window registers for session and resume notifications on a
  best-effort basis (`WTSRegisterSessionNotification`,
  `RegisterSuspendResumeNotification`), and a refusal leaves the sink as it
  was; delivery to the message-only window needs attended validation. While Fn
  is unknown nothing is swallowed and no key is named, and Fn is unknown while
  no observer subscription runs, so the hook cannot act on a state nobody
  reports.
- **Raw HID.** `fn_layer_trigger` names M3, M4 and M5 from function reports,
  wherever the snapshot holds them and in that order when it holds several,
  and M1 and M2 from keyboard reports while Fn is held. These keys cannot be
  swallowed, so they are observe-only: the key still reaches Windows.
- **The hook.** Fn+Page Up (M1) and Fn+Page Down (M2) are swallowed by a
  `WH_KEYBOARD_LL` hook, with managed's suppression latch (`Suppression::edge`:
  the first key-down decision holds until the key-up). The latches belong to the
  input stage, not to a hook generation, so a replaced hook inherits a press in
  progress. A latch ends at the hook's own key-up or at a Raw Input key-up the
  hook did not see. A swallowed latch also ends with the sink, at a session
  change, or when the key shows no hook edge for more than 5 s
  (`KBDLLHOOKSTRUCT.time`; FilterKeys can space repeats up to 2 s apart, so the
  limit is more than twice that), so a key-up Windows never delivered cannot
  swallow a later press. A passed latch ends only at a key-up, because the key
  went down in Windows and re-deciding it could leave the key stuck. A latch
  holds its decision and the `time` of the edge that made it in one word, and a
  Raw Input key-up clears it only when that press is not newer than the
  packet, in one compare-exchange that gives up if the word changed, since the
  sink can handle an earlier press's packets late. A Raw Input key-down the
  hook did not see sets a passed latch: it reached Windows undecided, so its
  repeats and release pass. The hook swallows an edge
  only when Fn is known pressed, the status admits exactly RZ09-0581 or
  RZ09-0528, the status admits the slot and the slot is overridden. An edge that
  Windows marks as injected is never shown to it. The first press queues the
  press and marks it held, so the Raw Input packet of the same key does not
  queue it again. Raw Input also names M1 and M2 for the case that the hook is
  not there, and never swallows.
- **M4 of the RZ09-0528.** `ShouldOverrideSpecialKey` is the binding's override
  or M4 on RZ09-0528 (`special_keys::should_override`, pinned by the `override`
  rows recorded from managed). It applies on the Raw Input and the
  Raw HID path, and the supervisor uses it to decide what to run, so a default
  M4 binding on RZ09-0528 is still handled. `Bound::overrides` is unchanged.
- **Hook thread and the 300 ms budget.** The hook has its own thread and owner
  token (`special_key_hook`), shared with neither the function-row hook nor the
  SnapTap hook. Windows removes a low-level hook whose callback exceeds
  `LowLevelHooksTimeout` (300 ms, silently) and counts each hook alone, so a
  shared thread would make one role's stall remove the other's hook. The cost
  is one more idle thread, which sleeps in `MsgWaitForMultipleObjectsEx`. No
  affinity, priority or power setting is applied to it. The callback reads
  atomics (Fn, the admission, the bindings' driver slots, the held keys) and,
  for a swallowed press, calls `Feed::press`. That takes the feed's mutex,
  does not allocate (the queue is created at its bound) and wakes the executor
  with a `watch` send; every other holder of the mutex runs a short assignment
  sequence under it and none waits, does I/O or sends IPC with it. A panicking decision ends the
  hook and passes its edge through.
- **Health check.** Managed's `LowLevelKeyboardHookHealthTracker` is ported as a
  lock-free ring of 64 hook observations (scan code, direction, message time).
  The hook records every non-injected Page Up and Page Down edge, and the Raw
  Input packet of the same edge consumes it. A packet with no matching
  observation, while the hook is installed, means Windows removed the hook, and
  the sink asks its thread to replace it (`ReinstallKeyboardHook`). The thread
  installs the new hook before it removes the old one, between two pump steps,
  so a failed install keeps its Win32 error for the diagnostics notice
  (`HookFailed`), and an unhook error that says Windows already removed the old
  hook counts as done. Both hooks live on that one thread, so they never decide
  one edge concurrently.
  A request within a second of the last is ignored, and the ring is cleared
  after each.
- **Supervision.** The sink runs while some admitted key is overridden. The hook
  runs while Page Up or Page Down is admitted and overridden, and stops when the
  binding or the admission goes, so no hook is installed that has nothing to
  do. A part that cannot start or ends alone is reported once while it repeats
  and started again after one second, as the reactive lighting sink is.

## Not part of this stage

- **The default Fn layer and function-row inputs.** The Raw HID decoders that
  publish the performance button, the RZ09-0581 Game mode and microphone keys
  (which native does not port), and the function row with its shared default
  Fn layer (Fn+P among its keys) are other roles'. The performance button is
  [its own role](windows-native-agent-performance-shortcut.md), and the layer
  runs in the
  [function-row hook](windows-native-agent-function-row.md#default-fn-layer).
  Only the five special keys are decoded here.
- **Local actions.** Every action that is not a Service request is a known gap
  and fails with a fixed notice, with no effect, as a managed effect that throws
  does: typed shortcuts and text, mouse, media keys, launching an application
  or website, microphone mute and lighting effect cycling (which also needs the
  lighting composition the Agent does not build). The notice names the slot and
  the action kind only, never a shortcut, text or target.
- **The Service capability.** The native Service publishes
  `specialKeyBindingsAccess` and `writableSpecialKeySlots` only when built with
  `service-special-key-bindings-v1` and while its Driver mode is confirmed, so
  the role admits
  nothing otherwise.
- **SnapTap, the Razer keyboard driver path and THX** are separate roles. Their
  bindings and `SpecialKeyBindingSource.SnapTapEnabled` are left alone.

## Deviations from managed

- A value cut inside a surrogate pair drops the half pair (managed keeps half a pair; a
  Rust string cannot).
- Website validation is an approximation of `Uri.TryCreate` (scheme, two
  slashes, host labels and port), matched to the 40 addresses the vectors
  record. It is used only to decide whether a custom website action overrides
  the default.
- A press of a key that a later status no longer admits is dropped when that
  status arrives. Managed runs a queued action regardless. A press whose action
  has already started finishes.
- A reconnect empties the press queue without a notice. Managed keeps queued
  presses across a reconnect and runs them afterwards; this role never runs a
  press from before the reconnect.
- The hook and the Raw Input sink do not share a window or a lock with the
  function-row hook. Managed runs one hook for all of its roles.
- Fn is the shared observer's, which follows managed's
  `FunctionKeyObservation` (the Razer-driver backend's observer): a short
  function report or a failed packet makes it unknown, and a device change, a
  session change or a resume releases it.
  Managed's special-key Fn ignores a short report and is never invalidated or
  reset (`SpecialKeyRawInput`). With the function row built too, a status that
  does not confirm Driver mode active also releases it. With the performance
  shortcuts built (their feature always builds this role), so does every one
  of their `ResetFunctionPInput` points: that status, a changed control access
  or power source, an unverified status and a reconnect. A release while Fn is
  held only lets keys through until the next function report.
- The hook is installed only while a key it could swallow is admitted and
  overridden. Managed keeps its hook for the life of its source.
- The hook health check ignores a miss within a second of the last
  replacement. Managed replaces for every miss. Managed also never replaces
  the hook for a Page Up or Page Down miss, only for a function-row or
  Blade 18 miss (`WindowsReactiveKeyboardSource`); this role replaces it for a
  page-key miss, because those two keys are the ones it swallows.
- A swallowed press whose key-up is lost stops being swallowed after 5 s without
  a hook edge, at a session change and when the sink ends. Managed has no
  expiry and no such reset.
- A press that Raw Input and the hook both see is queued once through the held
  keys, as in managed; a session change forgets the held keys and the
  swallow latches, which managed has no notion of.
- Gaming mode is read with `getStatus` over the same channel rules as the other
  roles' Service reads; managed uses its client's `GetStatusAsync`.

Vectors pin every other decision, including the .NET quirks they found:
U+001C to U+001F are not white space, `ToUpperInvariant` folds U+017F to `S` but
leaves U+0131, and named keys match ASCII case-insensitively only.

## Tests

The Agent tests script the file, the clock, the Service, the Raw Input events and
the starters of the sink and the hook, and open no hook, no Raw Input device, no
pipe and no real preference file. The platform tests (`special_key_hook`,
under `special-key-hook`, and `reactive_input` under `lighting-reactive-input`)
run over a scripted Win32 surface. They cover a missing,
corrupt, oversize, changed and deleted binding file; the backoff; a reader stuck
in a read; Service refusal, a dropped connection and a reconnect; a stuck
request against `press`; pass-through while the status is unknown; and stop and
cleanup on every path; every condition of the hook decision alone, the held
decision, Fn tracking, the M4 override, the health check and the supervisor's
start, retry and stop. CI lanes: `session_native::special_keys`,
`special_keys::input`, `session_native::function_key`,
`service_client::tests::stream`, `native_package` and `feature_lifetime` with
`agent-special-keys-v1`; `session_native::function_key`,
`session_native::function_row` and `session_native::special_keys` with
`agent-function-row-v1,agent-special-keys-v1`, where both roles read one
observer; plus the domain vector test in the workspace run.

## Not validated

Nothing here has installed the hook, registered Raw Input or reached a real
Service. End-to-end validation needs a native Service that publishes the special-key
capability, and an attended session on RZ09-0581 or RZ09-0528: press each key
with Fn held (confirming that Page Up and Page Down do not reach the focused
application while M1 and M2 are overridden), edit the preference file while
running, restart the Service, sleep and resume with the hook installed (the
health check must replace a hook Windows removed), and run the reactive lighting
role beside it, stopping each and confirming the other keeps receiving keys.
