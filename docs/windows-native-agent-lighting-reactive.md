# Native Agent key-triggered lighting

The managed Session Agent tells the Service which key the user pressed, so the
Service can light it under the Reactive and Ripple effects
(`ServiceReactiveLightingLoop` with `WindowsReactiveKeyboardSource`). The
native Agent candidate runs the same role when it is built with
`agent-lighting-reactive-v1`. The feature is off by default. Its build records
the marker `session-lighting-reactive-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker by name until a packaging stage admits
it. No stage selects it yet.

The role sends only the typed request the native Service already serves
(slice L4d): `pulseReactiveKey`. No IPC operation or field is new. The Service
owns the keyboard and renders the effect (AGENTS.md architecture rules 1 and
2). The Agent touches no hardware.

Managed paths are under `src/OpenBlade.Tray.Core/ReactiveKeyboardInput.cs`,
`src/OpenBlade.SessionAgent/WindowsReactiveKeyboardSource.cs` and
`ServiceReactiveLightingLoop.cs`. Native paths are
`rust/crates/openblade-domain/src/reactive_key_map.rs` (the key map),
`rust/crates/openblade-platform-windows/src/reactive_input/` (the Win32 input
sink) and `tools/openblade-windows-host/src/session_native/lighting/reactive/`
(the role).

## What the role does

- **Input is enabled only by ownership.** The role observes keys only while the
  verified status publishes Reactive or Ripple ownership
  (`Ownership::key_triggered`) and the verified model number is one the native
  Service serves. Every other time nothing is registered with Windows, and no
  key is queued.
- **Observe-only Raw Input.** One worker thread owns a message-only window
  registered for keyboard Raw Input (usage page 1, usage 6) with
  `RIDEV_INPUTSINK`, so keys are seen whatever window has the focus, and with
  `RIDEV_DEVNOTIFY`, so keyboards arriving and leaving are heard. Raw Input
  cannot delay, change or consume a key. The role shares nothing with the
  function-row `WH_KEYBOARD_LL` hook, so neither can hold up the other. The
  sink is the process's one Raw Input sink, which the role subscribes to
  (`watch_keyboards`) beside any other Agent role that needs Raw Input, such as
  the special keys (see "One sink, several subscribers" below).
- **Exact internal keyboard.** A packet's device handle is resolved once to its
  device name and classified by `KeyboardModel::from_device_path`, the port of
  managed's `ClassifyPath` (the `&MI_01` collection and the model's own VID and
  PID, with the 02C7, 02C5 and 02A0 exclusions). A packet of any other device
  never leaves the sink thread. A packet that carries no device (`SendInput`)
  is never resolved. The decision is kept per handle and forgotten when Windows
  reports that device arriving or leaving, because a handle can be replaced
  across sleep or a driver restart. A failed name query is not kept, so the next
  packet asks again.
- **Selected model.** The key press maps to a slot only when its device's model
  equals the model the status selected, as managed publishes only when the
  device kind equals the verified kind. The role names no model: the domain's
  `KeyboardModel::served` is the one list.
- **Timestamp.** Each key carries `QueryPerformanceCounter` as it is handled, as
  managed's `Stopwatch.GetTimestamp`, and it goes to the Service as
  `observedTimestamp`.
- **Bounded hand-off.** The sink thread queues into one 256-entry queue that
  drops the oldest pulse when it is full. The sender drains it in order, one
  `pulseReactiveKey` per pulse on the role's own stream pipe, and reports the
  overflow once.
- **Withdrawal and reconnect.** The selection and the queue share one lock, so
  a pulse can only be queued while the selection that admits it stands. A
  status that no longer names key-triggered ownership or a served model, a
  status that fails verification, or the end of the role withdraws the
  selection, empties the queue in the same step and unregisters the input. A
  status reconnect follows managed (`ServiceReactiveLightingLoop` keeps its
  Raw Input window and its last ownership across `Reconnecting` and stream
  failures, because tearing them down leaves a visible dead zone on every
  short pipe reconnect): the selection and the registration stay, and the
  queue is emptied, so nothing pressed before the reconnect is sent after it.
  The Service checks the ownership of every pulse it receives.
- **Sink epochs.** Each sink the supervisor starts has an epoch, and the feed
  drops a press whose epoch is not the current one. The epoch changes when a
  sink is started and again when it is retired, so keys that a worker delivers
  after a stop detached it never reach the queue of a later sink.
- **One owner for keyboard 1/6.** Windows keeps a single Raw Input registration
  per process for usage page 1, usage 6, and `RIDEV_REMOVE` removes it for the
  whole process. The platform crate therefore has one process-wide owner token
  (`reactive_input::KEYBOARD_INPUT`). A sink takes it before it registers and
  gives it back only after its own removal. While a worker that a stop detached
  is still stuck, it still holds the token, so a new sink fails with
  `ERROR_BUSY` (reported as `WatchFailed`) and is retried, instead of
  registering under a worker that would then remove the new entry. Any other
  component of the Agent that registers keyboard 1/6 must go through the same
  owner, which means subscribing to the sink.
- **One sink, several subscribers.** The role is one subscriber of the sink in
  `reactive_input`. The first subscriber starts the worker and registers, later
  ones join the running sink, and the keyboard registration is removed once, after
  the last subscriber has left (never while one remains, because `RIDEV_REMOVE`
  is process-wide). A subscriber of HID reports adds the page-only entries, and
  the worker removes just those when the last such subscriber leaves. Each subscriber names its own devices with its own `classify`;
  the worker resolves each device name once for all of them. This role's
  behaviour is unchanged by it: it subscribes to keyboard packets only, hears no
  HID report and no reset, and its callback and `opened` contract are as
  before. A panic in another subscriber's callback ends that subscriber alone.
- **Stop.** The supervisor starts the sink and returns before the Win32 setup
  finishes, then waits for the setup result beside the stop, so a message loop
  that hangs cannot block the Agent's stop. Stopping asks the worker to close
  its window and waits up to five seconds. A worker that is stuck finishes on
  its own and releases the window and the registration itself, on its own
  thread (a stop that came first is seen before the loop starts). The
  registration is removed with `RIDEV_REMOVE` and a null target, and the window
  and the class are destroyed by the thread that created them. A panic in the
  worker or in a window procedure is caught; it ends the watch, and the role
  starts it again after one second (managed `FailureRetryDelay`).

## Deviations from managed

1. **Queue.** Managed's `ReactiveKeyPulsePump` keeps 1024 pulses and trims to
   the newest 256 on overflow. The native queue keeps 256 and drops one oldest
   pulse at a time. Both keep the newest keys; the native bound is the smaller
   and the drop is not a burst.
2. **Send failures.** Managed retries each pulse three times, 25 ms apart. The
   native role sends a pulse once. A failed or unaccepted pulse drops the
   pulses waiting behind it, because they are keys pressed before a failure
   whose cause is unknown, and the next key sends again. Lighting an old key
   late would be worse than skipping it. One failure is reported once while it
   repeats.
3. **Transient availability.** Managed `ServiceReactiveLightingLoop` has a
   branch that treats a short unavailable status as still enabled. The native
   role does not port that branch. A reconnect keeps the registration, as
   managed does. A status that fails verification, which ends the status
   watcher with the loss of the origin, withdraws input at once.
4. **In-flight pulse.** `StreamChannel` retries a request once on a new pipe.
   A pulse that was being sent when the pipe broke may therefore still be
   completed after a reconnect, as in managed. The queue behind it is dropped.
5. **Raw Input callback.** The message pump keeps the callback reachable
   for the whole loop, so a device change sent from inside `GetMessageW` is
   not lost. Managed has no equivalent restriction to port.
6. **Registration.** Managed registers the whole generic desktop usage page
   and filters in code. The native sink registers keyboard usage 1/6 only; a
   keyboard is a keyboard on either path, and fewer packets reach the sink.

## The key map

`reactive_key_map` ports `Rz09_0581ReactiveKeyMap`, `Rz09_0528ReactiveKeyMap`
and the Blade 16 regional table without change: the standard, extended 0581 and
extended 0528 tables, the regional keys that override them, the 0581's
extended Print Screen slot, and the rejection of break codes and E1 prefixes.
Its vectors are generated from the managed maps, not typed by hand.

`tests/OpenBlade.Tray.Tests/ReactiveKeyMapNativeVectorsTests.cs` records
`tools/openblade-windows-host/tests/data/reactive-key-map-vectors.json` with
`OPENBLADE_REGENERATE_NATIVE_REACTIVE_KEY_MAP_VECTORS` set, and compares
against it otherwise. The vectors cover every 16-bit make code for flags 0 and
2 on both models, the flag-bit combinations of the codes that depend on them,
the device-path classification (including dotless i, dotted capital I, a
no-break space and a zero-width space, which fold to nothing in managed's
ordinal ASCII comparison), and the model numbers.
`rust/crates/openblade-domain/tests/reactive_key_map_vectors.rs` replays them.

The RZ09-0528 table is ported and replayed, because it was mechanical. It is
not selectable: `KeyboardModel::served` returns the RZ09-0581 only, and a
domain test pins that. The native Service does not admit RZ09-0528 lighting, so
the role selects nothing for it until that admission changes the list.

## Checks

The role's tests (`session_native::lighting` under the feature) script the
input sink, the clock and the Service replies. The sink's tests
(`reactive_input::tests`, under the platform crate's `lighting-reactive-input`
feature) run over a scripted Win32 surface: they create no window and register
no device. Real Raw Input, a real keyboard and the real window procedure are
left to attended validation.
