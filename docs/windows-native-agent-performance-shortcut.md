# Native Agent performance shortcuts

The managed Session Agent turns the RZ09-0581 (`02E0`) performance button into
a performance mode change (`WindowsReactiveKeyboardSource` and
`ServiceReactiveLightingLoop`). Its Fn+P runs through the shared default Fn
layer (`Blade18DefaultFnInputState`) on each catalogued model whose profile
assigns it, which the native Agent runs in the
[function-row hook](windows-native-agent-function-row.md#default-fn-layer):
an Agent built with both `agent-function-row-v1` and this role queues Fn+P
here as managed's `FunctionP` source. The native Agent
candidate builds the button's role
with `agent-performance-shortcut-v1`, which builds `agent-special-keys-v1` too:
managed decodes both in one keyboard source, and an M4 press the special keys
override is theirs, not the performance button's. The feature is off by
default. Its build records the marker `session-performance-shortcut-v1`, and
both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker by name until a packaging stage admits
it (the `WindowsNativeEpochTests` row covers the managed reader). No stage
selects it yet.

The role sends only requests the native Service already serves:
`setPerformanceOverride` (served with `service-thermal-mutation-v1`),
`cyclePerformanceShortcut` and `setPerformanceShortcutPreview` (served with
`service-performance-shortcut-v1`, see
[Performance shortcut](windows-native-thermal-mutation.md#performance-shortcut-service-performance-shortcut-v1)).
No IPC operation or field is new and no firmware command is added. The Service
owns the controller, admits each request and applies it (AGENTS.md
architecture rules 1 and 2); the Agent touches no hardware. A Service without
those features refuses the request, which fails that press.

Native paths:

- `rust/crates/openblade-domain/src/performance_shortcut/`: pure decisions.
  `input` holds the RZ09-0581 button decoder, `pump` the 1250 ms coalescing of
  managed `PerformanceShortcutTriggerPump` over a caller's clock, and `chain`
  the selection, staging, readback and outcome rules of managed
  `BeginPerformanceShortcut`, `CreatePerformanceShortcutOverride`,
  `PerformanceShortcutReadbackMatches` and `SendPerformanceShortcutAsync`.
- `tools/openblade-windows-host/src/session_native/performance_shortcut/`: the
  role. `input` is the input stage, `status` decodes a verified status once,
  `composition` runs the chain, the pump, the previews, the sends and the
  refresh over a Service port, `wire` writes the three requests and `notify`
  posts the Tray notification.
- Vectors, each recorded from the real managed code under
  `tools/openblade-windows-host/tests/data/`:
  `performance-shortcut-input-vectors.json` (60 rows: 10 sequences for each of
  six keyboard kinds, `PerformanceShortcutInputNativeVectorTests`),
  `performance-shortcut-pump-vectors.json` (9 schedules,
  `PerformanceShortcutPumpNativeVectorTests`),
  `performance-shortcut-composition-vectors.json` (29 native Service statuses
  through the real managed loop,
  `ServiceReactiveLightingLoopTests.NativePerformanceShortcutVectors`) and
  `fn-input-reset-vectors.json` (10 status sequences through the real managed
  loop, `ServiceReactiveLightingLoopTests.NativeFnInputResetVectors`). The
  existing `performance-shortcut-vectors.json` pins the next-preset choice
  both the Service and this role use.
- `rust/crates/openblade-domain/src/fn_input_reset.rs`: where managed runs
  `ResetFunctionPInput`, shared with the function row.

## What this stage does

- **Input.** One subscription to the shared keyboard Raw Input sink, for the
  life of the role, as managed's source runs for the life of its loop. Each
  packet is routed by the exact keyboard the sink classified, in managed
  `ProcessHid` order: a function report (report 4) feeds the special-key
  decoder, which sets the RZ09-0581 Fn and finds M4, then the M4 check, then
  (RZ09-0581 only) the performance decoder for the button (0xD3) in any slot.
  No key and no other report reaches a performance decoder, as in managed
  `Rz09_0581PerformanceShortcutRawHidInput`. A sink that ends or cannot start
  is reported once and started again after the retry delay with fresh
  decoders.
- **Fn.** The RZ09-0581's Fn is the input stage's own, as managed's
  `performanceFunctionKeyPressed` is: every readable function report sets it,
  before the M4 check can end the packet. Nothing resets it.
- **Admission.** The button needs none, as in managed: the Service decides the
  request.
- **M4.** An RZ09-0581 Fn+button press is M4, and a packet whose M4 press the
  special keys override ends there, as managed's `continue` does; the special
  keys act on it instead.
- **Resets.** Where managed runs `ResetFunctionPInput`, the shared Fn observer
  assumes Fn released: when the control access or the power source changed,
  when the default Fn layer's input admission (`IsBlade18FnInputAdmitted`) or
  the verified model's Fn-layer profile changed, on an unverified status, when
  a Driver-mode model (RZ09-0581, RZ09-0528) leaves confirmed Driver mode, and
  on a reconnect or a failed status. Statuses that merely do not confirm
  Driver mode, after it was already left, reset nothing: managed's Fn layer
  then reads the keyboard through its own hook. The function row applies the
  same rule (`openblade_domain::fn_input_reset`), so the releases do not depend
  on which roles run. A suspend or resume resets as well when the Agent also
  has the function row and the session power relay
  (`Shortcuts::cancel_function_p`), as managed's power notification does. The
  RZ09-0581's own Fn is not reset, as in managed. A reset cancels a pending Fn+P and clears its preview
  (`CancelPendingPerformanceShortcut(FunctionP)`); a pending button press
  stays queued.
- **Selection.** Each press selects the next preset from the latest verified,
  writable status: the classified cycle for the active power source, or, on
  unclassified external power, the ordinary cycle with managed's Custom intent
  and its admission checks. A burst chains from the preset the previous press
  selected until a new status replaces it or a send fails. Each selected press
  posts its preview and a Tray `CurrentMode` notification at once.
- **Sends.** Presses coalesce: the latest press is sent after a 1250 ms quiet
  period with no newer press, one send at a time. A selected preset is staged
  against the latest status and sent as `setPerformanceOverride` lasting until
  the power source changes, with the profile's Custom levels for Custom on a
  classified source; a press that selected nothing, from no status, an
  unverified or writes-blocked status, or an unadmitted unclassified one, sends
  `cyclePerformanceShortcut` with its source instead, as managed does.
- **Outcome.** A reply that is not Applied, or a failed exchange, asks for a
  refresh within 5 s; then the press's preview is cleared and awaited, the
  readback is checked and the chain completes. An Applied cycle shows the
  Service's message, a failure of the latest press posts `Failed`, and a send
  is never replayed. Notices are fixed diagnostics events without free-form
  text.
- **Transport.** Sends and previews run on their own thread with one report
  channel each, so a preview never waits behind an override. Previews from the
  input thread go through a queue of 32; a full queue skips that preview and
  reports it. The role verifies the Agent's own loaded origin before each send
  and ends on a mismatch. The role ends with its transport: when the transport
  thread cannot start, the Service authority is refused, the origin changes or
  the transport fails, the input stops too, so no press is shown that nothing
  would send, and the transport's error is the role's. At a stop the pending
  press is canceled, the clears it leaves are sent for at most 2 s, and a send
  in flight is dropped, never resent.

## Deviations from managed

- **Fn+P needs the function row.** An Agent built with this role alone has
  no layer to read Fn+P from, so P passes through. Managed cancels a pending
  Fn+P only when the verified model has a layer profile; native cancels it on
  every reset, which only matters when one is pending.
- **No refresh readback.** The installed Service offers the Agent no
  performance readback: `WindowsInstalledServiceAuthority` does not implement
  `InstalledObservationAuthority`, whose contract requires every generation's
  `observeState` path to read performance or refuse. The refresh therefore
  reports `Unsupported` and takes managed's refresh-failed branch, so an
  uncertain or refused send always shows the failure for the latest press. It
  is not replaced with `getStatus`, which carries no fresh readback.
- **Session change.** A session change also resets the M4 state; managed has
  no such reset. The RZ09-0581 Fn is kept, as managed keeps it across every
  reset: a Fn held when the session locks or the laptop sleeps stays held
  until the next function report, exactly as in managed.
- **M4 state.** The M4 check keeps its own pressed state over the same reports
  rather than reading the special keys' decoder, so the two can differ across a
  restart of one subscription and not the other.
- **Applied message.** The preset in an applied cycle's message is read from
  the text after the last ` selected `; managed reads the same text with
  `Enum.TryParse`, which also accepts a comma list the Service never sends.
- **Stop.** Managed lets its last clears finish while its client closes; this
  role waits for them for at most 2 s.

## Tests

The Agent tests script the sink, the clock, the Service and the Tray window,
and register no Raw Input device, open no pipe and post no message. They cover
the routing, keys and keyboard reports that never trigger, the RZ09-0581's
own Fn across short reports, an overridden M4 packet and every reset, the
recorded managed Fn resets through the real `observe`, the M4 skip, the
sink's restart and stop, the burst
and its quiet period, the cycle fallback, a Service that is down, an uncertain
override settled only by its readback, Blocked and Failed replies, a hung
send, a hung refresh, a stop during a send, a stop drain that runs out, a full
preview queue, a power-source change before the send, a reconnect that
releases Fn and keeps the pending press, a stop in the quiet period, a
failed origin check, a transport that ends the role, and the 29 recorded
managed compositions. The domain vector test `performance_shortcut_vectors`
replays the input vectors with the decoders' own Fn and checks it against
managed's before each step, and `service_status::fn_input_reset` replays the
recorded resets from the status members alone. CI lanes:
`session_native::performance_shortcut`, `session_native::special_keys`,
`service_client::tests::stream`, `native_package`, `feature_lifetime` and
`session_native::function_key` with `agent-performance-shortcut-v1`;
`session_native::performance_shortcut`, `session_native::special_keys`,
`session_native::function_key` and `session_native::function_row` with all
three key roles; plus the domain vector test in the workspace run.

## Not validated

Nothing here has registered Raw Input or reached a real Service. End-to-end
validation needs a native Service built with `service-thermal-mutation-v1` and
`service-performance-shortcut-v1` and an attended session on RZ09-0581: press
the button once and in a burst on each power source, including unclassified
external power, confirm the Tray notification and the preview, unplug during
the quiet period, stop the Service during a send, and run the special keys and
the function row beside it with M4 overridden and not.
