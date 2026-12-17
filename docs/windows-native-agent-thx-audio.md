# Native Agent THX audio (stage 3: reads, explicit writes and application profiles)

The managed Session Agent serves THX audio to the Tray over the current-user
Audio IPC (`SessionAudioPipeServer`, pipe `OpenBlade.Session.Audio.v2`,
protocol 2) and runs every vendor call in an isolated helper process
(`ThxAudioHelperProcessClient`, `ThxAudioHelperHost`, `ThxAudioHelperCommand`).
The native Agent candidate builds that endpoint with `agent-thx-audio-v1`.
The feature is off by default. Its build records the marker
`session-thx-audio-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker by name until a packaging stage admits
it (the `WindowsNativeEpochTests` row covers the managed reader). No stage
selects it yet.

Stage 1 served discovery, Read and Connect. Stage 2 added the five explicit
typed writes the Tray sends, `setSpatial`, `setEqualizer`, `selectPreset`,
`setEnhancement` and `applyApplicationProfile`, with managed's gate and
outcomes, for exactly the stacks managed admits writes for: the V4 `rznb12`
stack on RZ09-0581 and the V4 `rznb11` stack on RZ09-0528 and RZ09-0530. The
Tray-facing Audio IPC is unchanged: no member, operation or protocol version
is new and no firmware command is added. Stage 3 adds managed's automatic
application profiles: with the per-user THX integration preference on, the
active power profile's application routing on, a known foreground executable
and the exact recognized active Realtek output, the Agent applies that
profile's settings for the foreground application through the same
dispatcher and helper as the Tray's writes (see [Automatic application
profiles](#automatic-application-profiles)). See [THX audio](thx-audio.md)
for the managed integration and its model scope.

Native paths, all under
`tools/openblade-windows-host/src/session_native/thx_audio/`:

- `thx_audio.rs`: the endpoint. One listener on the managed pipe name and
  protected one-SID ACL (`pipe::Endpoint::current_user_audio`), one request
  per connection, the managed frame bounds and timeouts, peer authorization
  before dispatch and before the reply, and origin verification.
- `wire.rs`: managed `SessionAudioIpcCodec` (request parsing, response
  validation and the 64 KiB frame) and the typed messages.
- `dispatcher.rs`: managed `SessionAudioRequestDispatcher` for explicit
  and automatic requests: discovery is admission only, Read and Connect go
  to the helper client, and a write passes the dispatcher's own checks
  before it becomes a helper request. The confirmed map and the write pause
  follow managed.
- `admission.rs`, `admission/driver_api.rs`, `admission/windows.rs`: managed
  `ThxAudioCompatibility`, `WindowsThxAudioAdmissionSource.Check` and
  `WindowsThxDriverApiDiscovery` for the V4 stacks. `windows.rs` holds the
  Win32 primitives (process walk, image and parent reads, the pinned client
  file) and builds in tests too; `windows/host.rs` composes them with the
  registry, SCM, driver-store and catalog reads of `driver_trust::windows`.
  These two are the only parts that read Windows.
- `helper.rs`, `helper/client.rs`, `helper/command.rs`, `helper/curves.rs`,
  `helper/system_effects.rs`, `helper/vendor_json.rs`, `helper/windows.rs`:
  the helper. `helper.rs` is managed `ThxAudioHelperRequest` and
  `ThxAudioHelperResponse` and the readback match; the client starts, bounds
  and retires one helper at a time; the command runs inside the helper;
  `curves.rs` is managed's factory equalizer curves; `vendor_json.rs` reads
  the vendor client's values and writes a gain or level as .NET writes a
  double; `system_effects.rs` is managed `ReadSystemEffectsDisabled`'s
  matching; `windows.rs` is the process, pipe, job, vendor client loader and
  the Windows suppliers.
- `profiles.rs`: managed `ThxAudioApplicationProfileCatalog` (231 rows,
  strictly ordinal, pinned to a recorded managed dump).
- `operations.rs`: managed `DispatchAsync` and `RunAutomationAsync` around
  the dispatcher: explicit requests and automatic applications hold it in
  turn, and explicit requests pause and resume the automation.
- `automation.rs` and `automation/`: `coordinator.rs` is managed
  `ThxAudioAutomationCoordinator`, `controller.rs` managed
  `SessionThxAudioAutomationController.ApplyCoreAsync`, `status.rs` the
  status half of managed `Observe`, `output.rs` managed
  `WindowsThxActiveOutput.Classify` and the foreground executable name,
  `preference.rs` the integration preference read, and `windows.rs` the
  Windows sources (the foreground thread, output watch, preference poll and
  the session checks). Only `windows.rs` reads Windows.

Shared platform code in `rust/crates/openblade-platform-windows`:
`process_snapshot::visit_processes` is the one Toolhelp walker (it ends only
on `ERROR_NO_MORE_FILES`), and `default_render_output` (feature
`default-render-output`, over the crate's `core_audio` COM boundary that the
lighting input adapters also use) is managed `WindowsThxActiveOutput`'s
read-only default output observation; `default_render_output::watch` reports
every endpoint change and every render multimedia or console default change
for the automation. `application::watcher::ForegroundExecutables` (feature
`foreground-watcher`) is the foreground hook of the native application
reporter resampled for the automation: it reports the current foreground
executable path once at start, on each foreground or desktop event and on
request, and a newer notice supersedes an unpublished one.

## What this stage does

- **Endpoint.** Frames are an `i32` little-endian length of 1 to 65,536 and
  a UTF-8 JSON body. A frame is read within 2 s and a reply written within
  2 s. Discovery, Read and Connect have 10 s and writes 15 s; a stop, the
  deadline or origin loss cancels the dispatch, waits for it to end and writes
  no reply. A malformed frame, a refused peer or a response that fails
  managed validation closes the connection without a reply, as managed does.
- **Admission.** In managed order: an interactive user that is not
  LocalSystem; Razer and the exact product name in both registry sources
  (`HARDWARE\DESCRIPTION\System\BIOS` and
  `SYSTEM\CurrentControlSet\Control\SystemInformation`), with the RZ09-0328
  exclusion reason; a present exact USB identity and exact codec hardware ID;
  no competing Razer or THX process; then the components. Components are the
  pinned native client (`ThxV4Native_v1.1.1.0.dll`, the downloaded artifact's
  exact size and SHA-256, held without write or delete sharing, every path
  component from the drive root refused if it is a link or reparse point), and
  the installed service and APO API packages bound to present SWC devnodes
  under the exact codec, each verified against exactly one top-level
  DriverStore catalog under the Microsoft Windows Hardware Compatibility
  Publisher, and the running service binary. Package builds are observations:
  their catalog identities and the service path form the driver stack
  identity, which changes after an update, and no build is allowlisted
  (AGENTS.md, API-based driver compatibility). Each profile carries managed's
  `MutationAllowed`; all three V4 profiles admit writes, so an admitted V4
  stack reports `Available`.
- **Helper.** A helper is this Agent image started with exactly
  `--thx-audio-helper <pipe> <parent>`; the entry checks the arguments first,
  a helper never acquires the Agent origin, and no other argument selects
  helper mode. The Agent creates a one-instance pipe named for its process ID
  and a random nonce under the current user's protected ACL, as the first
  instance of that name, and assigns the helper to its own kill-on-close job
  before any exchange. When the helper connects, the Agent checks the pipe
  client's process ID before it writes the first request, and authorizes the
  client identity once, after the first reply is read and before that reply
  is used; this order holds whether or not the client tracks its security
  context dynamically. The helper restricts its DLL search to System32,
  connects at identification level within 5 s, and requires that the pipe
  server is its Toolhelp parent and runs its own image. The pipe carries
  managed's line protocol: one `ThxAudioHelperRequest` line (`operation`
  first, then the request's members, `version` and `endpoint`) and one
  `ThxAudioHelperResponse` line back, each bounded at 64 KiB. A read has 8 s
  and a write 12 s. A timeout, cancellation, malformed or invalid reply, or
  abnormal exit terminates the helper's whole job, as managed
  `Kill(entireProcessTree: true)` does, and confirms its exit; any other
  non-success closes it gracefully within 2 s. A helper whose exit cannot be
  confirmed blocks every later request until it is seen to have exited.
- **Reads.** The helper reruns full admission for every request and loads the
  vendor client only when a request reaches it. Each output is registered once
  per helper as `{"productId":…,"endpointId":…}` and unregistered on exit in
  registration order. The first read of each V4 stack identity reads both
  outputs, as the recovered 1621 pairing check requires, without a build
  selector. A changed model or stack identity refuses the request with
  managed's "Connect again" error and ends the helper, so no registration or
  read survives an update. State follows managed `ReadState`: the RZ09-0581
  speakers show seven bands, levels round half away from zero, every vendor
  value is bounded as managed bounds it, and a writable stack publishes the
  factory preset curves and application profiles (`Available` when the
  vendor's preset list offers a catalog preset, else `Unavailable`). After a
  successful read the helper observes `systemEffectsDisabled` for the
  requested output only, as managed
  `WindowsThxActiveOutput.ReadSystemEffectsDisabled` does: the multimedia and
  console default render endpoints must be the same active device whose THX
  product and endpoint properties name this product and output, and its
  `FxProperties` value `{1da5d803-…},5` in the 64-bit registry reads 0 or 1.
  Anything else, or any failure, is `null`. This is a Core Audio and registry
  read; it activates no audio control interface.
- **Writes, in the dispatcher.** A write is parsed and validated as managed
  validates it, then needs a confirmed read of that output with no write
  pause, and for `setEqualizer` an available switch, for `selectPreset` the
  preset, and for `applyApplicationProfile` the profile and mode from that
  read. `setSpatial` and `setEqualizer` become helper `setProperty` requests
  for `spatial_enabled` and `eq_enabled`; the others keep their members.
- **Writes, in the helper.** In managed `Execute` order: fresh admission;
  the exact product; a writable profile ("This THX stack requires
  model-specific write validation."); a stack identity; for `selectPreset`,
  seven gains on RZ09-0581 speakers and ten elsewhere; the registered
  identity; this helper's both-endpoint read of the current stack identity
  ("Read both THX endpoints before controlling this driver stack."); the
  vendor client; registration and service status. Then a second fresh
  admission must still be available and writable for the same model and
  stack, and a full read of the output must succeed. Only then may a setter
  run:
  - `setProperty` calls `SetProperty(device, id, "true" | "false", null)`,
    even when the value already matches.
  - `selectPreset` maps `voice` to the vendor's `podcast`, needs the preset in
    the vendor's list, does nothing if the preset is selected and every band
    is within 0.0001 dB, else selects the preset when it differs and sets all
    ten `eq_band_N_gain_db` values as `Float` (RZ09-0581 speakers get three
    leading zero bands).
  - `setEnhancement` sets the switch when it differs, then, when enabling
    with a level, the 0..1 level as `Float` when it differs by more than
    1e-6.
  - `applyApplicationProfile` resolves the catalog preset, needs it in the
    vendor's list, turns spatial audio on when it is off, and selects the
    preset when it is not selected.

  Gains and levels are written as System.Text.Json writes a double: shortest
  round-trip digits, `1E-05` below 0.0001, `-0` for negative zero. The
  vectors pin these texts. A setter that returns `false` stops the sequence:
  "The THX mutation was not acknowledged." The sequence is followed by a full
  readback without the advisory Windows-effects call; it must show the
  requested value ("The THX mutation could not be confirmed by readback."
  otherwise). A preset or profile the vendor does not list fails before any
  setter runs. From the first possible submission on, every fault is
  `Indeterminate` ("THX mutation readback failed: …"). Any non-success ends
  the helper.
- **Uncertain writes.** A write that times out or is canceled is
  `Indeterminate` with "The THX helper timed out after a possible mutation.
  Read state before retrying."; a crash, malformed or invalid reply, or
  abnormal exit is `Indeterminate` with "The THX helper ended after a possible
  mutation: …"; a non-success whose helper exit cannot be confirmed is
  `Indeterminate` and blocks THX audio until that helper exits. The client
  holds no copy of a request, so nothing is sent again. The dispatcher then
  clears the output's confirmed state (both outputs when admission is no
  longer available) and pauses writes and Connect until an explicit Read
  succeeds; Connect confirms but never clears the pause. A successful write
  keeps the previous `systemEffectsDisabled`, which only reads refresh.

## Automatic application profiles

Stage 3 ports managed `ServiceThxAudioAutomationLoop`,
`ThxAudioAutomationCoordinator`, `SessionThxAudioAutomationController`,
`WindowsThxForegroundSource` and the preference read, with their conditions,
order, pause and reset:

- **Status.** The Service status watcher hands every verified, fresh status
  to the automation and marks it unavailable on a reconnect or a status that
  fails verification, as managed `Observe` and `MarkUnavailable`. Settings
  apply only with a verified device, writes not blocked, Active control, no
  potential controller or controller-detection warning, the `thxAudio`
  capability ReadWrite for the exact model's product (RZ09-0581 with
  `rznb12`, RZ09-0528 and RZ09-0530 with `rznb11`), a power source that is
  PluggedIn, Battery or UsbC and was not merely retained, and that power
  profile's THX settings. A THX member the managed status codec refuses
  (malformed or not well-formed settings in any of the three profiles, or a
  malformed capability, model number or observation reason) withdraws the
  settings, as managed's refused status does.
- **Destination.** With the integration preference on, settings whose
  application routing is on, a known foreground executable (its file name,
  normalized; `ApplicationFrameHost.exe` and a blank name are unknown) and a
  recognized active output, the destination is those settings, the first rule
  for the executable ignoring ordinal case, the output and the executable.
  Anything else withdraws the destination and cancels a running application.
  The active output is the multimedia default render device on the exact
  host's V4 profile whose name ends in `(Realtek Audio Jack)` (optionally
  numbered); the built-in container is the speakers and any other container
  the headphones.
- **Coordinator.** At most one application runs. A changed destination waits
  for the running one and is then applied once; foreground changes never
  queue a history. A destination applied once is not applied again until it
  changes or is withdrawn, and a failed or unavailable application is not
  retried. An application that may have submitted a write without confirming
  it (`Indeterminate`, including any fault after a possible submission)
  pauses the automation.
- **Application.** One application holds the dispatcher for its whole batch.
  It reads the output through the automatic path, which never clears a write
  pause and is refused while one holds. It stops `Unavailable` when the
  readback has no voice clarity, lacks sound normalization the settings need,
  or does not offer the rule's application profile and mode or the preset.
  Then it sends only the writes whose readback differs: the application
  profile (Immersive and Competitive rules) or the preset with its curve,
  spatial audio (on for every rule, else the settings' switch), the equalizer
  switch, voice clarity and, on the speakers, sound normalization. Before
  every request it checks cancellation, the active input session, a fresh
  read of the integration preference, the session again and that the active
  output is still the target's. Each helper request keeps its own fresh
  admission, both-endpoint read and readback.
- **Explicit requests.** A Tray Read or write pauses the automation and
  cancels its running application before it waits for the dispatcher. A
  confirmed Read or write resumes it after the application it found running
  has ended, without replaying the destination; a newer manual request keeps
  it paused. Every explicit reply with a state reports the pause in
  `applicationAutomationPaused`. Discovery and Connect do neither.
- **Sources.** A foreground thread samples the foreground executable once at
  start, on each foreground or desktop switch and whenever the default output
  or any endpoint changes, and reports it with a fresh output read unless a
  newer notice arrived meanwhile. The preference file
  (`%LOCALAPPDATA%\OpenBlade\preferences.json`, `thxAudioIntegrationEnabled`)
  is read freshly before every request and polled every second for the
  coordinator. A missing, unreadable, oversized or malformed file, or a
  member that is not a JSON boolean, is off. Of repeated members the last
  one counts, as managed reads them, and arrays or objects nested deeper
  than managed's `MaxDepth` of 64 (counting the root object) are off.
- **Stop.** Stop, a lost Origin, a fatal endpoint error or a source failure
  (including a sources thread that ends without reporting one, as a panic
  does) ends the endpoint, waits for its started dispatch, then retires the
  automation: the running application is canceled and awaited and nothing is
  applied afterwards. The helper is then closed as in stage 2.

## Deliberate differences from managed

- **Legacy THX is not served.** RZ09-0482, RZ09-0483 and RZ09-0484 pass host
  and controller admission and then report `LegacyComponentsUnavailable` with
  "This native Session Agent does not serve the legacy THX backend yet." Their
  profiles keep managed's `MutationAllowed`, but no request reaches a helper.
- **Automation sources.** The automation reads only the camelCase status
  members the Service writes. The preference read takes only
  `thxAudioIntegrationEnabled`, and other members are not validated. Managed
  falls back to its defaults, and so to off, when any member of the
  preference record does not bind, at any depth: for example a wrong JSON
  type, `null` or an undefined name for an enum such as `theme`, a number
  out of range, a malformed date, or a lone surrogate in a known string such
  as `customAccentColor`. The vectors pin five such cases. Full parity is
  deferred to a shared fail-closed preference validator for THX, the
  function row and special keys, which comes before cutover. The file is
  polled every second by length and write time instead of managed's
  directory watcher with its one-second fallback; the controller still reads
  it freshly before every request. The active input session also requires
  the console session, as the native application reporter does, so the
  automation applies nothing in a remote session where managed would. The
  foreground resolution is the native application reporter's, which also
  rechecks the window owner, session and process after the image read.
  Endpoint numbering in the output name is matched in ASCII digits: an
  output numbered in other decimal digits, which managed `\d` matches, is
  not recognized (the vectors name it).
- **No base-audio proof.** Discovery never carries the `baseAudio`
  diagnostic proof. Managed attaches it on RZ09-0528, RZ09-0530 and
  RZ09-0581 from `WindowsThxBaseAudioAdmission` through the dispatcher's
  sanitizer; it is diagnostic only and gates no read or write, but the Tray
  shows a native Agent's discovery without it. Porting it needs the pinned
  `ThxBaseAudioPackage` recipe, the inbox servicing-catalog trust and the
  managed inventory digest and redaction rules, which are left to the THX setup
  stage.
- **The helper line reader is stricter.** The native helper writes and reads
  managed's request lines member for member (the vectors compare them), and
  refuses what managed refuses: a foreign version, a member the request does
  not declare, a missing member (a nullable one included), a discriminator
  that is not first, and every request `Validate` refuses. Managed's reader
  uses `JsonSerializerDefaults.Web`, so it also accepts member names in another
  case and numbers in quotes; the native reader refuses those. Only the
  helper's own parent writes this pipe, and neither client writes such a
  line. The bound is 64 KiB in bytes rather than UTF-16 units.
- **JSON text.** Replies are written by `serde_json`, not System.Text.Json:
  member order matches, but whole doubles are written with a fraction
  (`1.0`) and non-ASCII text is not escaped. Both read identically, which the
  vectors compare. Values passed to the vendor client and request lines are
  written as .NET writes them. A fractional value reaches the same double and
  so the same text whenever it arrived with at most 15 significant digits,
  which `serde_json` reads exactly. A longer one, such as
  `0.10000000000000005`, can read one unit in the last place away, because the
  crate does not enable `float_roundtrip`; its text then differs in the last
  digit, far inside the 0.0001 dB gain tolerance.
- **Failures as results.** The helper client reports every failure as a
  result, as the managed client does, so managed's dispatcher handlers for a
  throwing worker have no counterpart. Error texts name the managed exception
  type a failure stands for.

## Vectors and tests

Each vector file is recorded from the real managed code under
`tools/openblade-windows-host/tests/data/` and replayed by Rust tests:

- `session-audio-vectors.json` (`SessionAudioNativeVectorTests`): 34 request
  bodies through `SessionAudioIpcCodec.ReadRequestAsync`, 19 response bodies
  through `ReadResponseAsync`, and 20 request sequences (89 steps) through the
  real `SessionAudioRequestDispatcher` with a scripted admission and worker,
  covering the discovery availability matrix, confirmation, every write
  operation's helper request and outcome, readback mismatch and an
  indeterminate helper result (the pause until an explicit Read), a write
  after Connect only, invalidation of one or both outputs, and the
  dispatcher's own refusals. Each step compares the exact helper request
  lines.
- `thx-helper-read-vectors.json` (`ThxAudioHelperNativeVectorTests`): 29 cases
  through the real `ThxAudioHelperCommand` over a scripted vendor client,
  admission and `readSystemEffectsDisabled` supplier (including one that
  throws), recording each response line and every vendor and supplier call
  with its device. The scripted client refuses a call on a device the command
  has not registered.
- `thx-helper-write-vectors.json` (`ThxAudioHelperWriteNativeVectorTests`): 79
  cases through the real `ThxAudioHelperCommand` over a stateful scripted
  vendor client that keeps each device's state apart and whose setters change
  what later reads of that device return, recording each response line and
  every admission, registration, getter, setter (with its value text and
  type) and selection call with its device: each operation's success and
  skipped setters, the gain and level texts, the 0.0001 dB gain and 0.000001
  level tolerances on either side, gain counts per model and output, RZ09-0530
  factory curves on both outputs,
  unknown presets and executables, refused, ignored and throwing setters and
  selections, readback faults, a fault in the pre-write read, a read-only
  stack, a write before or without the endpoint probe, an identity change
  before the write and at the second admission (stack, model, competing
  controller, withdrawn write admission), an unavailable admission, a service
  that is not ready, successive writes on one helper, and invalid lines with
  the exception managed names for each (`JsonException`,
  `NotSupportedException` for a discriminator that is not first, and
  `InvalidDataException` for an empty or null line and what `Validate`
  refuses).
- `thx-helper-client-vectors.json` (`ThxAudioHelperClientNativeVectorTests`):
  20 cases through the real `ThxAudioHelperProcessClient` over scripted
  children (100 ms read and 150 ms write bounds), recording every result and
  every start, assignment, exchange line, close, exit confirmation and
  termination: writes reusing the read's helper, a write timeout that is never
  resent, a read timeout, a crash, abnormal and clean exits as a write is
  answered, invalid answers, a read-only answer, the helper's own
  indeterminate answer and refusal, unconfirmed exits after a write and a
  read, a graceful close that falls back to termination, unconfirmed
  termination after a timeout and a crash, and start and containment
  failures.
- `thx-audio-automation-vectors.json` (`ThxAudioAutomationNativeVectorTests`):
  7 named settings as the Service status writes them; 35 statuses edited on
  the wire and read through the managed status codec into a ready
  coordinator (each admission condition, the model and product pairs, the
  power sources, and settings the codec refuses); 14 coordinator sequences
  (83 steps) through the real `ThxAudioAutomationCoordinator` over a scripted
  controller (the opt-ins, foreground changes, name normalization, edited and
  withdrawn settings, unretried failures, rules matched ignoring ordinal
  case, a new executable without a rule, and the pause after an
  indeterminate application or a manual request until a reset); 39
  applications through the real `SessionThxAudioAutomationController` over a
  scripted dispatch and session, recording every request frame and the
  outcome (each write and skip, the preset and its gains compared apart, a
  catalog entry matched ignoring case, refusals, readback faults, failures before
  and after a possible submission, cancellation, and the session, preference
  and output changing between requests); 10 sequences (67 steps) through the
  real dispatcher, coordinator and controller wired as `Program.cs` wires
  them over a scripted worker, recording each explicit or automatic reply,
  the helper lines and the pause (including automatic reads and Connect
  refused during a write pause, and Connect, discovery and a read without a
  state, none of which pauses or resumes); 22 output names through
  `WindowsThxActiveOutput.Classify`; and 31 preference files through
  `UiPreferenceStore.LoadAsync`, including repeated members, a non-boolean
  member before an enabled one, nesting at and past the depth limit,
  unknown members managed skips unread, and malformed other members.
- `thx-application-profile-catalog.json`
  (`ThxAudioApplicationProfileCatalogNativeVectorTests`): every managed
  catalog row in ordinal order and `MaximumProfiles`. The Rust rows must equal
  it, stay strictly ascending for `resolve`'s binary search, and resolve each
  row and mode exactly.

Managed `Check` and `WindowsThxDriverApiDiscovery.Evaluate` read Windows or
the file system directly, so their order, messages and binding rules are
ported as Rust unit tests over a scripted host and in-memory package files
rather than recorded. Native tests add: a hung write bounded by the 12 s
write timeout and never resent; a write canceled by a stop; a write whose
helper dies, for each fault kind; the dispatcher over the real client, where
a write lost with its helper pauses writes and Connect without starting a
helper until an explicit Read; a parent lost while the helper answers a write,
which ends the helper with its devices unregistered and the queued write not
run; a fault in the setter sequence before its first setter, which is
indeterminate; managed member order for every request kind; and the .NET
double text. The helper command is also tested for malformed and oversized
lines, parent loss (EOF), a client that cannot be loaded, a vendor fault
mid-read and a new helper after an update. None of these tests starts a
process, loads the vendor client or calls a setter on a device. The Win32
primitives of `admission/windows.rs` build in tests, and a few read-only tests
run them on the runner: the Toolhelp walk to its `ERROR_NO_MORE_FILES` end,
and this process's parent and image. The shared pipe has a test that a second
first-instance create of a name fails.

The automation's own tests run the real dispatcher over a scripted helper
and session: foreground churn during an application applies only the newest
destination after it; the output or the preference changing before a write
submits nothing and does not pause, and after a write pauses without replay;
a withdrawn opt-in cancels the application and applying it again works; the
Service status lost during an automatic write pauses and nothing is
replayed, while one lost during the read does not pause; a helper lost
during an automatic write pauses until a confirmed explicit read, which does
not replay the destination; an explicit read cancels the running
application and resolves the uncertainty it left; stop, a source failure, a
sources thread that ends without reporting one and a fatal endpoint error
retire the automation; a reset waits for the running application and loses
to a newer manual request; a destination that changes during an uncertain
application waits for an explicit read; an application sends nothing
while an explicit write is uncertain; an application canceled while it
waits for the dispatcher is uncertain; a stale, unverified or reconnected
Service status applies nothing; and the preference poll and the foreground
file name. The foreground sampler's tests in `openblade-platform-windows`
run over a scripted desktop.

CI runs the role's tests alone (`session_native::thx_audio`,
`session_native::thx_audio::automation`, `driver_trust`, `native_package`,
`feature_lifetime`), checks the installed Agent build alone and beside every
other Agent role, and lints both. The foreground sampler runs with the
platform crate's `foreground-watcher` feature, alone and beside
`default-render-output`.

## Not validated

Nothing in `admission/windows/host.rs` or `helper/windows.rs` has run on a
laptop: the SetupAPI and configuration manager inventory, the SCM service
binary, the helper process, its pipe, job and parent checks, the vendor client
load and calls (the setters included), the default output and
`FxProperties` reads, and the automation's Windows sources: the foreground
hook and sampler, the output change notifications, the preference poll and
the session checks. The setter ABI follows managed `ThxAudioNativeAdapter`
(`SetProperty(device, id, value, type)` with a null type for a switch, and
`SelectPreset(device, group, preset)`, cdecl, UTF-8, one-byte boolean
result); no native setter has been called. RZ09-0528, RZ09-0530 and the
recovered 1621 runtime stay experimental under the managed integration's own
terms.

Before a packaging stage admits the feature, an attended run on RZ09-0581,
RZ09-0528 and RZ09-0530 with their THX stacks installed, with the user's
authorization for these reversible audio writes, needs to confirm:

1. Reads: discovery's availability, a read of both outputs with
   `systemEffectsDisabled`, refusal while Synapse runs, a fresh read after a
   THX driver update, and that no helper outlives the Agent.
2. Baseline: Read both outputs and save each one's spatial switch, equalizer
   switch, selected preset and gains, sound normalization (speakers) and
   voice clarity with their levels, and the selected native profile.
3. One value at a time, per output: send one write through the Tray (spatial
   off or on, equalizer switch, a different preset with its curve, one
   enhancement level, an application profile), confirm the reply's state and
   a fresh Read show it, then restore the saved value with the same typed
   write (the saved preset with its saved gains; for an application profile,
   the saved preset and spatial switch) and confirm the restoration by Read.
   RZ09-0581 speakers take seven gains. A disabling write carries no level,
   so restore an enhancement that was off at baseline in two writes: enable
   it at its saved level, then disable it, and confirm both the switch and the
   level by Read.
4. If a write is indeterminate or a restoration cannot be confirmed, stop
   writing, Read, record the state and report it; do not repeat the write.
5. Application profiles, after the baseline of step 2, with the THX
   integration preference and one power profile's application routing on
   and a rule for a test executable: bring that executable to the
   foreground on the speakers and confirm by Read that exactly the rule's
   settings were applied once; switch quickly between several applications
   and confirm only the last one applies; plug in and remove headphones and
   confirm the output follows the Realtek jack; confirm nothing applies with
   the preference off, routing off, Synapse running, an unknown or hosted
   (`ApplicationFrameHost`) foreground, another output or a locked or
   switched desktop. Interrupt an application with a Tray change and confirm
   the automation pauses until the Tray reads, then does not reapply. Stop
   the Agent during an application and confirm nothing applies after it.
   Restore the saved baseline with typed Tray writes and confirm it by Read.

## Later stages

The legacy COM backend and the base-audio diagnostic proof are not
implemented. Their seams are the legacy profiles' refusal in admission and
the dispatcher's discovery response for `baseAudio`.
