# Native Agent special keys

The managed Session Agent binds the five special keys (M1 to M5) to actions
(`SpecialKeyBindingSource`, `SpecialKeyActionExecutor`, the keyboard hook and
Raw Input observers). The native Agent candidate builds the first part of the
same role with `agent-special-keys-v1`: the per-user binding file, the
admission a status gives, a bounded press queue, and the typed Service requests
a bound key sends. The feature is off by default. Its build records the marker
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

- `rust/crates/openblade-domain/src/special_keys.rs`: pure decisions, no
  allocation: the shortcut parser, the keyboard suppression latch, the Raw Input
  state and the two Raw HID decoders.
- `tools/openblade-windows-host/src/session_native/special_keys/`: the role.
  `bindings` reads the file, `source` keeps it current, `status` decodes the
  admission, `feed` is the press queue, `plan` chooses the effect and `wire`
  writes the two requests.
- `tools/openblade-windows-host/tests/data/special-keys-vectors.json`: managed
  outputs recorded by `SpecialKeyActionExecutorTests.NativeVectors` (it runs the
  real managed code) and replayed by the domain and Agent tests.

## What this stage does

- **Bindings.** The role polls `%LOCALAPPDATA%\OpenBlade\preferences.json` once
  a second by length and write time and reads the `specialKeyBindings` member
  when it changes, as `UiPreferenceStore` does (BOM allowed, 1 MiB cap, member
  names without regard to ASCII case, slot and kind as names or integers, an
  undefined slot skipped, an undefined kind Default, the first element of a
  slot wins). A missing file, a `null` member or no member is every slot Default.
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

## Not part of this stage

- **The input stage.** The low-level keyboard hook (Fn plus Page Up or Page
  Down), the Raw Input keyboard and Raw HID registrations, Fn-layer state and
  the sharing of the one keyboard Raw Input registration with reactive
  lighting (the `KEYBOARD_INPUT` owner token) are not built. The pure decisions
  for them are in the domain crate with managed vectors, but nothing queues a
  press. The native function row has no Fn observation either, so the input
  stage needs that design first.
  It must also force the M4 override on RZ09-0528 when M4 keeps its default
  action (managed `WindowsReactiveKeyboardSource.ShouldOverrideSpecialKey`,
  applied on both the Raw Input and the Raw HID path); `Bound::overrides`
  returns only the configured driver-mode slots.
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

- Other members of the preference file are not validated. Managed fails the
  whole read when, for example, `snapTapEnabled` is not a boolean; this role
  reads only `specialKeyBindings`.
- A JSON text with a lone surrogate fails the read; managed keeps it. A value
  cut inside a surrogate pair drops the half pair (managed keeps half a pair; a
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
- Gaming mode is read with `getStatus` over the same channel rules as the other
  roles' Service reads; managed uses its client's `GetStatusAsync`.

Vectors pin every other decision, including the .NET quirks they found:
U+001C to U+001F are not white space, `ToUpperInvariant` folds U+017F to `S` but
leaves U+0131, and named keys match ASCII case-insensitively only.

## Tests

The Agent tests script the file, the clock and the Service and open no hook, no
Raw Input device, no pipe and no real preference file. They cover a missing,
corrupt, oversize, changed and deleted binding file; the backoff; a reader stuck
in a read; Service refusal, a dropped connection and a reconnect; a stuck
request against `press`; pass-through while the status is unknown; and stop and
cleanup on every path. CI lanes: `session_native::special_keys`,
`service_client::tests::stream`, `native_package` and `feature_lifetime` with
`agent-special-keys-v1`, plus the domain vector test in the workspace run.

## Not validated

Nothing here has registered an input hook or reached a real Service. End-to-end
validation needs the input stage, a native Service that publishes the special-key
capability, and an attended session on RZ09-0581 or RZ09-0528: press each key
with Fn held, edit the preference file while running, and restart the Service.
