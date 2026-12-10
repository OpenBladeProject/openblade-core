# Native Agent microphone mute indicator

The managed Session Agent sends the Service the microphone's mute state
(`ServiceMicrophoneMuteIndicatorLoop`, with `WindowsMicrophoneMuteStateSource`).
The native Agent candidate runs the same role when it is built with
`agent-microphone-mute-v1`. The feature is off by default and independent of
`agent-lighting-input-v1`. Its build records the marker
`session-microphone-mute-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker by name until a packaging stage admits
it (the `WindowsNativeEpochTests` row covers the managed reader). No stage
selects it yet.

The role sends only a request the native Service already serves:
`applyOneShotLaptopControl` with `{control: 3, enabled: muted}`, the
microphone mute indicator control. No IPC operation or field is new. The
Service owns the keyboard controller and applies it (AGENTS.md architecture
rules 1 and 2). The Agent touches no hardware.

Native paths are `tools/openblade-windows-host/src/session_native/lighting/microphone/`
for the role, `.../lighting/mute_indicator/` for the mute machine, loops and
transport it shares with the playback mute role, and
`rust/crates/openblade-platform-windows/src/lighting_input/mute.rs` for the
Core Audio watch.

## Behavior

- Eligible while the status says `DeviceVerified`, not `WritesBlocked`, and
  `Capabilities.OneShotLaptopControls` lists the microphone mute indicator
  (wire value 3). The playback mute capability does not stand in for it.
- The state is on only when at least one default capture endpoint exists and
  every distinct one is muted. The watch binds the default capture endpoint of
  the console, multimedia and communications roles, once per distinct device id.
  No capture endpoint is a known off state, not an unknown one. A watch with no
  state (a failed read, a rebind in progress) sends nothing.
- A change of any bound endpoint's mute or of a default capture device
  recomputes the state and sends it when it differs from the last one sent.
  A rebind releases every previous endpoint before it binds again, also when
  the new bind fails, and drops a late notification of a replaced binding.
- A reconnect or an unreadable status forgets what was sent, so the current
  state goes out again once the status is eligible, and so does the first status
  of a new subscription. Blocked ends sending until the next status. Failed or
  an exception waits 2 s and tries again; the third failure of the same state
  gives up on it until the state changes or the connection renews. A watch that
  fails or ends is started again after 2 s. Losing the origin ends the role.

## Shared with the playback role

The playback role (`agent-lighting-input-v1`) and this role run the same
machine, send loop, watch supervisor and Service transport. They differ in the
endpoints they watch (the default console render endpoint against the capture
endpoints), the capability they need and the request they send. Diagnostics
notices carry the role. The playback role's tests run unchanged against the
shared parts.

## Not validated

Nothing here has opened a capture endpoint or reached a real Service.
End-to-end validation needs a native Service and an attended session on a model
that lists the microphone mute indicator: mute and unmute a microphone, switch
the default capture device, and restart the Service.
