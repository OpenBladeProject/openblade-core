# Native Agent THX audio (stage 1: reads)

The managed Session Agent serves THX audio to the Tray over the current-user
Audio IPC (`SessionAudioPipeServer`, pipe `OpenBlade.Session.Audio.v2`,
protocol 2) and runs every vendor call in an isolated helper process
(`ThxAudioHelperProcessClient`, `ThxAudioHelperHost`, `ThxAudioHelperCommand`).
The native Agent candidate builds the read side of that endpoint with
`agent-thx-audio-v1`. The feature is off by default. Its build records the
marker `session-thx-audio-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker by name until a packaging stage admits
it (the `WindowsNativeEpochTests` row covers the managed reader). No stage
selects it yet.

Stage 1 serves discovery, Read and Connect for the exact admitted models with
managed admission, and answers every mutation as managed answers it for a
stack that allows reads only. The Tray-facing Audio IPC is unchanged: no
member, operation or protocol version is new, no firmware command is added,
and nothing writes an audio setting. See [THX audio](thx-audio.md) for the
managed integration and its model scope.

Native paths, all under
`tools/openblade-windows-host/src/session_native/thx_audio/`:

- `thx_audio.rs`: the endpoint. One listener on the managed pipe name and
  protected one-SID ACL (`pipe::Endpoint::current_user_audio`), one request
  per connection, the managed frame bounds and timeouts, peer authorization
  before dispatch and before the reply, and origin verification.
- `wire.rs`: managed `SessionAudioIpcCodec` (request parsing, response
  validation and the 64 KiB frame) and the typed messages.
- `dispatcher.rs`: managed `SessionAudioRequestDispatcher` for explicit
  requests: discovery is admission only, Read and Connect go to the helper
  client, and mutations pass the dispatcher's own checks first. The confirmed
  map and the mutation pause follow managed.
- `admission.rs`, `admission/driver_api.rs`, `admission/windows.rs`: managed
  `ThxAudioCompatibility`, `WindowsThxAudioAdmissionSource.Check` and
  `WindowsThxDriverApiDiscovery` for the V4 stacks. `windows.rs` holds the
  Win32 primitives (process walk, image and parent reads, the pinned client
  file) and builds in tests too; `windows/host.rs` composes them with the
  registry, SCM, driver-store and catalog reads of `driver_trust::windows`.
  These two are the only parts that read Windows.
- `helper.rs`, `helper/client.rs`, `helper/command.rs`,
  `helper/system_effects.rs`, `helper/windows.rs`: the helper. The client
  starts, bounds and retires one helper at a time; the command runs inside the
  helper; `system_effects.rs` is managed `ReadSystemEffectsDisabled`'s
  matching; `windows.rs` is the process, pipe, job, vendor client loader and
  the Windows suppliers.
- `profiles.rs`: managed `ThxAudioApplicationProfileCatalog` (231 rows,
  strictly ordinal, pinned to a recorded managed dump).

Shared platform code in `rust/crates/openblade-platform-windows`:
`process_snapshot::visit_processes` is the one Toolhelp walker (it ends only
on `ERROR_NO_MORE_FILES`), and `default_render_output` (feature
`default-render-output`, over the crate's `core_audio` COM boundary that the
lighting input adapters also use) is managed `WindowsThxActiveOutput`'s
read-only default output observation.

## What this stage does

- **Endpoint.** Frames are an `i32` little-endian length of 1 to 65,536 and
  a UTF-8 JSON body. A frame is read within 2 s and a reply written within
  2 s. Discovery, Read and Connect have 10 s and mutations 15 s; a stop, the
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
  the
  installed service and APO API packages bound to present SWC devnodes under
  the exact codec, each verified against exactly one top-level DriverStore
  catalog under the Microsoft Windows Hardware Compatibility Publisher, and
  the running service binary. Package builds are observations: their catalog
  identities and the service path form the driver stack identity, which
  changes after an update, and no build is allowlisted (AGENTS.md, API-based
  driver compatibility). An admitted V4 stack reports `AvailableReadOnly`.
- **Helper.** A helper is this Agent image started with exactly
  `--thx-audio-helper <pipe> <parent>`; the entry checks the arguments first,
  a helper never acquires the Agent origin, and no other argument selects
  helper mode. The Agent creates a one-instance pipe named for its process ID
  and a random nonce under the current user's protected ACL, as the first
  instance of that name, and assigns the helper to its own kill-on-close job
  before any exchange. When the helper connects, the Agent checks the pipe
  client's process ID before it writes the first request, and authorizes the
  client identity once, after the first reply is read, because Windows cannot
  impersonate a pipe client before data has been read from it; the reply is
  used only after that check. The helper restricts its DLL search to System32,
  connects at identification level within 5 s, and requires that the pipe
  server is its Toolhelp parent and runs its own image. Each request has 8 s.
  A timeout, cancellation, malformed or invalid reply, or abnormal exit
  terminates the helper's whole job, as managed
  `Kill(entireProcessTree: true)` does, and confirms its exit; any other
  non-success closes it gracefully within 2 s. A helper whose exit cannot be
  confirmed blocks every later request until it is seen to have exited.
- **Reads.** The helper reruns full admission for every request and loads the
  vendor client only when a read reaches it. Each output is registered once
  per helper as `{"productId":…,"endpointId":…}` and unregistered on exit in
  registration order. The first read of each V4 stack identity reads both
  outputs, as the recovered 1621 pairing check requires, without a build
  selector. A changed model or stack identity refuses the request with
  managed's "Connect again" error and ends the helper, so no registration or
  read survives an update. State follows managed `ReadState`: the RZ09-0581
  speakers show seven bands, levels round half away from zero, the
  application catalog lists what the vendor's preset list offers, and every
  vendor value is bounded as managed bounds it. After a successful read the
  helper observes `systemEffectsDisabled` for the requested output only, as
  managed `WindowsThxActiveOutput.ReadSystemEffectsDisabled` does: the
  multimedia and console default render endpoints must be the same active
  device whose THX product and endpoint properties name this product and
  output, and its `FxProperties` value `{1da5d803-…},5` in the 64-bit
  registry reads 0 or 1. Anything else, or any failure, is `null`. This is a
  Core Audio and registry read; it activates no audio control interface.
- **Mutations.** A mutation is parsed and validated as managed validates it
  and passes the dispatcher's checks (a confirmed read of that output, no
  pause, the preset and application profile from that read). The helper
  client then runs a fresh admission and answers `Unavailable` with
  "This THX stack requires model-specific write validation.", or the
  admission's own refusal, and retires an active helper as managed does after
  a non-success. No mutation reaches a helper or the vendor client.

## Deliberate differences from managed

- **Writes are not admitted.** Managed profiles allow mutations; stage 1
  forces every profile read-only (`Profile::MUTATION_ALLOWED`), so an admitted
  stack reports `AvailableReadOnly`, application profiles are `ObservedOnly`,
  and factory preset curves are empty, as managed reports a read-only stack.
  Managed would start a helper for a mutation; stage 1 refuses it in the
  client without one.
- **Legacy THX is not served.** RZ09-0482, RZ09-0483 and RZ09-0484 pass host
  and controller admission and then report `LegacyComponentsUnavailable` with
  "This native Session Agent does not serve the legacy THX backend yet."
- **No automation.** Nothing dispatches an automatic request, and
  `applicationAutomationPaused` is always `false`.
- **No base-audio proof.** Discovery never carries the `baseAudio`
  diagnostic proof. Managed attaches it on RZ09-0528, RZ09-0530 and
  RZ09-0581 from `WindowsThxBaseAudioAdmission` through the dispatcher's
  sanitizer; it is diagnostic only and gates no read, but the Tray shows a
  native Agent's discovery without it. Porting it needs the pinned
  `ThxBaseAudioPackage` recipe, the inbox servicing-catalog trust and the
  managed inventory digest and redaction rules, which are left to a later
  stage.
- **The helper protocol is private.** One `{"version":2,"endpoint":N}` line
  per read and one `ThxAudioHelperResponse`-shaped line back, bounded at
  64 KiB in bytes rather than UTF-16 units. Managed's typed mutation lines
  have no counterpart.
- **JSON text.** Replies are written by `serde_json`, not System.Text.Json:
  member order matches, but whole doubles are written with a fraction
  (`1.0`) and non-ASCII text is not escaped. Both read identically, which the
  vectors compare.
- **Failures as results.** The helper client reports every failure as a
  result, as the managed client does, so managed's dispatcher handlers for a
  throwing worker have no counterpart. Error texts name the managed exception
  type a failure stands for.

## Vectors and tests

Each vector file is recorded from the real managed code under
`tools/openblade-windows-host/tests/data/` and replayed by Rust tests:

- `session-audio-vectors.json` (`SessionAudioNativeVectorTests`): 34 request
  bodies through `SessionAudioIpcCodec.ReadRequestAsync`, 19 response bodies
  through `ReadResponseAsync`, and 11 request sequences (44 steps) through the
  real `SessionAudioRequestDispatcher` with a scripted admission and worker,
  covering the discovery availability matrix, confirmation, the mutation
  pause and the dispatcher's own refusals.
- `thx-helper-read-vectors.json` (`ThxAudioHelperNativeVectorTests`): 29 cases
  through the real `ThxAudioHelperCommand` over a scripted vendor client,
  admission and `readSystemEffectsDisabled` supplier (including one that
  throws), recording each response line and the registration and supplier
  calls.
- `thx-application-profile-catalog.json`
  (`ThxAudioApplicationProfileCatalogNativeVectorTests`): every managed
  catalog row in ordinal order and `MaximumProfiles`. The Rust rows must equal
  it, stay strictly ascending for `resolve`'s binary search, and resolve each
  row and mode exactly.

Managed `Check` and `WindowsThxDriverApiDiscovery.Evaluate` read Windows or
the file system directly, so their order, messages and binding rules are
ported as Rust unit tests over a scripted host and in-memory package files
rather than recorded. The helper client is tested over scripted children:
start and containment failures, crash, hang, cancellation, malformed and
abnormal replies, the unresolved-child block, mutation refusal and shutdown.
The helper command is tested for malformed and oversized lines, parent loss
(EOF), a client that cannot be loaded, a vendor fault mid-read and a new
helper after an update. None of these tests starts a process or loads the
vendor client. The Win32 primitives of `admission/windows.rs` build in tests,
and a few read-only tests run them on the runner: the Toolhelp walk to its
`ERROR_NO_MORE_FILES` end, and this process's parent and image. The shared
pipe has a test that a second first-instance create of a name fails.

CI runs the role's tests alone (`session_native::thx_audio`, `driver_trust`,
`native_package`, `feature_lifetime`), checks the installed Agent build alone
and beside every other Agent role, and lints both.

## Not validated

Nothing in `admission/windows/host.rs` or `helper/windows.rs` has run on a
laptop: the SetupAPI and configuration manager inventory, the SCM service
binary, the helper process, its pipe, job and parent checks, the vendor client
load and calls, and the default output and `FxProperties` reads. Before a
packaging stage admits the feature, an attended run on RZ09-0581, RZ09-0528
and RZ09-0530 with their THX stacks installed needs to confirm discovery's
availability, a read of both outputs with `systemEffectsDisabled`, refusal
while Synapse runs, a fresh read after a THX driver update, and that no helper
outlives the Agent. Reads change no audio setting, so this needs no write
authorization.

## Later stages

Writes (managed `SetProperty` and `SelectPreset` with readback), profile
automation, the legacy COM backend and the base-audio diagnostic proof are not
implemented. Their seams are the `Vendor` trait (read calls only),
`HelperRequest::Mutation` and the client's in-process refusal,
`Profile::MUTATION_ALLOWED`, the dispatcher's explicit-only dispatch, and the
dispatcher's discovery response for `baseAudio`.
