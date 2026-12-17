# Native Agent performance shortcuts

The managed Session Agent turns three physical shortcuts into a performance
mode change: the RZ09-0581 (`02E0`) performance button, RZ09-0581 Fn+P and
RZ09-0528 (`02C6`) Fn+P (`WindowsReactiveKeyboardSource` and
`ServiceReactiveLightingLoop`). The native Agent candidate builds the same role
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
  `input` holds the two models' decoders, `pump` the 1250 ms coalescing of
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
  `performance-shortcut-input-vectors.json` (108 rows: 18 sequences for each of
  six keyboard kinds, `PerformanceShortcutInputNativeVectorTests`),
  `performance-shortcut-pump-vectors.json` (9 schedules,
  `PerformanceShortcutPumpNativeVectorTests`) and
  `performance-shortcut-composition-vectors.json` (29 native Service statuses
  through the real managed loop,
  `ServiceReactiveLightingLoopTests.NativePerformanceShortcutVectors`). The
  existing `performance-shortcut-vectors.json` pins the next-preset choice
  both the Service and this role use.

## What this stage does

- **Input.** One subscription to the shared keyboard Raw Input sink, for the
  life of the role, as managed's source runs for the life of its loop. Each
  packet is routed by the exact keyboard the sink classified, in managed
  `ProcessHid` and `ProcessKeyboard` order: an Fn-layer report feeds the
  RZ09-0528 Fn correlator, then the special-key decoder, which sets the
  RZ09-0581 Fn and finds M4, then the M4 check, then (RZ09-0581 only) the
  performance decoder for the button (0xD3) and Fn+P; a key feeds the
  RZ09-0528 Fn+P correlator, then the RZ09-0581 Fn+P key path. A press of the
  same shortcut on the report and the key is one press. A sink that ends or
  cannot start is reported once and started again after the retry delay with
  fresh decoders.
- **Fn.** The RZ09-0581's Fn is the input stage's own, as managed's
  `performanceFunctionKeyPressed` is: every readable function report sets it,
  before the M4 check can end the packet, and the keyboard report and the key
  read it. Nothing resets it, so Fn+P works while Fn is held whatever the
  Service publishes.
- **Admission.** The RZ09-0581 paths need none, as in managed: the Service
  decides the request. RZ09-0528 Fn+P is admitted only while the verified status
  names exactly RZ09-0528 and confirms Driver mode active (managed
  `IsRz090528FunctionPAdmitted`); its correlator forgets Fn whenever it is not.
  The native Service publishes Driver mode only for RZ09-0581, so RZ09-0528
  Fn+P cannot fire against any current native Service. Managed's Service
  maintains and publishes Driver mode on RZ09-0528 too, so this is a gap of the
  native Service, not a managed rule.
- **M4.** An RZ09-0581 Fn+button press is M4, and a packet whose M4 press the
  special keys override ends there, as managed's `continue` does; the special
  keys act on it instead.
- **Resets.** At managed's `ResetFunctionPInput` points (the control access or
  the power source changed, an unverified status, a status that does not
  confirm Driver mode active, a reconnect) the shared Fn observer assumes Fn
  released and the RZ09-0528 correlator resets. The RZ09-0581's own Fn is not
  reset, as in managed. A reset cancels no queued press, as in managed.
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

- **No refresh readback.** The installed Service offers the Agent no
  performance readback: `WindowsInstalledServiceAuthority` does not implement
  `InstalledObservationAuthority`, whose contract requires every generation's
  `observeState` path to read performance or refuse. The refresh therefore
  reports `Unsupported` and takes managed's refresh-failed branch, so an
  uncertain or refused send always shows the failure for the latest press. It
  is not replaced with `getStatus`, which carries no fresh readback.
- **Session change.** A session change also resets the RZ09-0528 correlator and
  the M4 state; managed has no such reset.
  The RZ09-0581 Fn is kept, as managed keeps it across every reset: a Fn held
  when the session locks or the laptop sleeps stays held until the next
  function report, so a plain P until then is Fn+P, exactly as in managed.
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
the routing, the RZ09-0581's own Fn across short reports, an overridden M4
packet and every reset, Fn+P while Fn is held through statuses that do not
confirm Driver mode active (the real `observe` reset), the M4 skip, the
RZ09-0528 admission and every reset, the sink's restart and stop, the burst
and its quiet period, the cycle fallback, a Service that is down, an uncertain
override settled only by its readback, Blocked and Failed replies, a hung
send, a hung refresh, a stop during a send, a stop drain that runs out, a full
preview queue, a power-source change before the send, a reconnect that
withdraws admission and keeps the pending press, a stop in the quiet period, a
failed origin check, a transport that ends the role, and the 29 recorded
managed compositions. The domain vector test `performance_shortcut_vectors`
replays the input vectors with the decoders' own Fn, through managed's resets,
and checks it against managed's before each step. CI lanes:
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
the button and Fn+P once and in a burst on each power source, including
unclassified external power, hold Fn across a status refresh and press P
again, confirm the Tray notification and the preview, unplug during the quiet
period, stop the Service during a send, and run the special keys and the
function row beside it with M4 overridden and not. RZ09-0528 Fn+P needs a
native Service that publishes its Driver mode, which none does yet; until
then it is validated only against the recorded managed vectors.
