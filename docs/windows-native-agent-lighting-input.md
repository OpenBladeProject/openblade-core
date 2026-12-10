# Native Agent lighting input

The managed Session Agent sends the Service three things only the signed-in
session can see: the default playback endpoint's mute state
(`ServicePlaybackMuteIndicatorLoop`), a 17 by 6 sample of the screen
(`ServiceAmbientLightingLoop`) and the playback peak level
(`ServiceAudioMeterLightingLoop`). The native Agent candidate runs the same
roles when it is built with `agent-lighting-input-v1`. The feature is off by
default. Its build records the marker `session-lighting-input-v1`, and both
package readers (`native_package::capabilities` and `NativeArtifact.Inspect`)
refuse an image that carries the feature or the marker by name until a
packaging stage admits it. No stage selects it yet.

The roles send only the typed requests the native Service already serves
(slice L4d): `setPlaybackMuteIndicator` and `pushAmbientLightingFrame`. No IPC
operation or field is new. The Service owns the keyboard and renders what it
receives (AGENTS.md architecture rules 1 and 2). The Agent touches no hardware.

Managed paths are under `src/OpenBlade.SessionAgent/`; native paths are under
`tools/openblade-windows-host/src/session_native/lighting/input/` and, for the
Windows adapters, `rust/crates/openblade-platform-windows/src/lighting_input/`.

## Managed inventory

### Playback mute (`ServiceMuteIndicatorLoop`)

- Eligible while the status says `DeviceVerified`, not `WritesBlocked`, and
  `Capabilities.SupportsPlaybackMuteIndicator`.
- The default render endpoint's mute state comes from
  `WindowsPlaybackMuteStateSource` (`IAudioEndpointVolume` and its
  notification, following default-device changes). An unknown state (no
  endpoint, a failed bind) is never sent.
- A state is sent when it differs from the last one the Service accepted.
  What was accepted is forgotten on a new connection, when delivery becomes
  possible or impossible, and when a status subscription opens, so the current
  state is sent again after every reconnect.
- Blocked ends sending until the next status. Failed or an exception waits
  `FailureRetryInterval` (2 s) and tries again; the third failure of the same
  state gives up on it until the state changes or the connection renews
  (`MaxConsecutiveFailures`). A watch that fails or ends is started again
  after 2 s.

### Ambient (`ServiceAmbientLightingLoop`)

- Renders only while `LightingRendererOwnership` is `AmbientAwareness` and the
  desired lighting carries `AmbientAwarenessLightingParameters`, at the
  status's effective `LightingRefreshRate` (30 or 60 Hz).
- Samples the primary display into a 17 by 6 top-down DIB with one halftone
  `StretchBlt` of the chosen region (`Full`, `Left`, `Top`, `Right`, `Bottom`;
  the half of the display for the last four), then maps BGRA to RGB with the
  layout holes black (`AmbientFrameMapper`).
- Cadence (`SessionLightingFrameCadence`): a changed frame is sent and keeps
  the active interval (`TicksPerSecond / rate`, 333333 or 166666 ticks); an
  unchanged frame is skipped, slows to the 200 ms static interval after 15
  unchanged frames (30 after 60 Hz), and is sent again once 5 s passed since
  the last send. Pacing (`SessionLightingFramePacer`): 30 Hz waits each
  interval; 60 Hz keeps absolute deadlines and skips deadlines already past.
- A sampler failure recreates the sampler after 1 s; a failed or unaccepted
  send (anything but Applied) waits 1 s and keeps it.

### Audio meter (`ServiceAudioMeterLightingLoop`)

- Renders only under `AudioMeter` ownership with `AudioMeterLightingParameters`
  (color boost 1 to 4 in steps of 0.25, decay 0 to 2000 ms in steps of 250).
- Reads `IAudioMeterInformation.GetPeakValue` of the default multimedia render
  endpoint, binding again at the next read after a default-output change.
  `RenderFrame` lights `ceil(clamp(peak * boost, 0, 1) * 17)` columns,
  green rising to yellow over the left half and yellow falling to red over the
  right half, and `AudioMeterDecaySmoother` lets a falling level fall by the
  whole width over the decay time while a rising level shows at once.
- The cadence, pacer and failure rules are the ambient loop's.

## Native mapping

| Managed | Native |
| --- | --- |
| `ServiceMuteIndicatorLoop` state | `input/machine.rs` (pure), `input/feed.rs` |
| Send loop and watch loop | `input/mute.rs`: `poll`, `supervise` |
| `WindowsPlaybackMuteStateSource` | `lighting_input::mute` (platform): a worker on its own COM thread |
| Ambient and meter loops | `input/frames.rs`: `run` follows the feed, `render` is one configuration |
| Cadence, pacer | `input/cadence.rs` (pure) |
| `RenderFrame`, `RenderColumns`, `AudioMeterDecaySmoother` | `input/render.rs` (pure) |
| Ownership, rate, parameters, eligibility | `input/status.rs` over `service_status/lighting_input.rs` |
| Screen sampler | `lighting_input::screen` (platform) |
| Peak meter | `lighting_input::meter` (platform) |
| `SetPlaybackMuteIndicatorAsync` | `input/wire.rs` over `ReportChannel::exchange_on` |
| `PushAmbientLightingFrameAsync` | `input/wire.rs` over `StreamChannel::exchange_on` |
| Failures and notices | `Event::LightingInput` in the Agent diagnostics |

The frame role's per-frame Service check is bounded: `StreamChannel` proves the
Service generation in full about once a second and makes only cheap checks
(original process still running, origin trust live, pipe peer unchanged) between
those proofs, falling back to a full proof on any doubt. See the stream channel
section of [the lighting policy design](windows-native-agent-lighting-policy.md).

The status watcher hands every verified, fresh status to `input::publish_status`,
which decodes it once into what the roles need. The mute role and the frame
role are two supervised features, each on its own Service transport thread, so
a slow screen capture never delays a mute update.

### Platform split

The Windows adapters live in `openblade-platform-windows` behind the
`lighting-input` feature, which adds no `windows-sys` module. That crate is the
established home of the Agent's unsafe Windows adapters, and `windows-sys`
carries no COM interfaces, so the adapters declare the few vtables they use
(`IMMDeviceEnumerator`, `IMMDevice`, `IAudioEndpointVolume`,
`IAudioMeterInformation`, `IMMNotificationClient`,
`IAudioEndpointVolumeCallback`) and are tested by calling the callback objects
through their own vtables. The host crate keeps every decision. Win32 and COM
sit behind small traits (`Endpoints`, `Source`) so every test injects a fake.

- COM is initialized (multithreaded) on the thread that uses it and released
  on that thread, in the order interface, enumerator, apartment.
- A callback never blocks, never calls back into COM and catches panics. The
  mute watch hands a notification to its worker through a mailbox that keeps
  the newest value, tagged with the binding it came from, so a late
  notification of a replaced endpoint is dropped.
- The meter and the mute watch subscribe to default-device changes before they
  bind. The meter acknowledges only the generation read before the bind. The
  mute worker clears its rebind flag with a swap before it binds, so a change
  during the bind sets the flag again and is bound at the next turn.
- The mute watch returns as soon as its thread runs and reports the Core Audio
  setup through a callback. The role waits for it beside its stop, so a Core
  Audio that never answers cannot hold up the Agent's stop; dropping a watch
  still waits up to five seconds for its worker, as managed does, and a worker
  still inside Core Audio releases its own objects when it returns.
- The meter and the sampler open on the frame role's own transport thread and
  are not moved to a worker: each read of the peak is as synchronous as the
  open, so a worker would only move the exposure to the reads, and the
  feature lifetime already bounds the wait for a role that does not stop.
  Opening the sampler calls GDI only.

## Deviations

- Models with uniform lighting frames (`supportsUniformLightingFrames`) take
  managed's uniform branch, which is not implemented here. The frame role
  stays ineligible on them rather than send spatial frames they do not use.
  Models without uniform frames, the models this role targets, are unchanged.
- An undefined refresh rate, region, color boost or decay in the status makes
  the frame role ineligible. Managed would throw inside its render task.
- The frame role requires the whole desired lighting to be well formed
  (`is_well_formed`), not only its parameters, so a malformed color or
  brightness also blocks the frames; managed reads only the parameters it
  renders. The Service refuses frames under a malformed lighting as well.
- Ineligibility is reported once while it lasts (`FramesIneligible` in the
  Agent diagnostics, with the role and `UniformFrames` or `Malformed`), but
  only when the Service publishes a frame role's ownership; managed has no
  such case for a malformed status, and throws for neither.
- An acceptance that arrives after a reconnect is dropped by its epoch, as in
  the suppression role, and a repeated failure is one diagnostic notice until
  a request succeeds or the failure changes; managed traces each one.
- The cadence reads the monotonic clock where managed reads `GetUtcNow`.
- The clock ticks in whole milliseconds, so a wait is rounded up to the next
  millisecond: the 30 Hz cadence waits 34 ms where managed's timer also rounds
  to the system tick.
- The screen is sampled on the transport thread, one capture at a time; managed
  samples on the thread pool.
- Managed validates the peak and the boost inside the sampler; native
  validates both on every read, with the same ranges.
- Managed's test sources are not recorded: the managed loops run only against
  Windows sources, so no recorder produces vectors. The tests cite managed's
  lines and `ServiceAudioMeterLightingLoopTests` cases, and the byte vectors
  are `RenderColumns` evaluated column by column.

## Gap: the microphone mute indicator

Managed also sends the microphone's mute state (`ServiceMicrophoneMuteIndicatorLoop`,
through `applyOneShotLaptopControl` with the microphone mute indicator
control). The native Service serves that request; the native Agent has no role
that sends it. This slice does not implement it (AGENTS.md architecture rule
9): a model that shows the microphone indicator gets no update from a native
Agent until a role lands. It needs its own source (the default capture
endpoint), its own eligibility and its own tests.

## Not validated

Nothing here has opened a Core Audio endpoint, captured a screen or reached a
real Service. End-to-end validation needs a native Service and an attended
session with an ambient and an audio meter effect on a model that serves them,
and a default-output switch while the meter runs.
