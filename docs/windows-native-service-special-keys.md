# Native Service special-key binding capability

The managed Service tells the Session Agent which special keys (M1 to M5) it may
bind: `capabilities.specialKeyBindingsAccess` and
`capabilities.writableSpecialKeySlots`. The native Service candidate publishes
the same pair when it is built with `service-special-key-bindings-v1`, so the
native Agent's special-keys role (`agent-special-keys-v1`) can admit a key. The
feature is off by default. Its build records the marker
`service-special-key-bindings-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker by name until a packaging stage admits
it (the `WindowsNativeEpochTests` row covers the managed reader). No stage
selects it yet.

The feature adds no request, no hardware command and no write of its own. It
changes only the capability record the status publishes. It implies what a bound
key needs from the Service:

- `service-lighting-v1`, the lighting composition managed's port belongs to;
- `service-keyboard-driver-mode-v1`, the owner whose confirmed Driver mode gates
  the pair;
- `service-performance-shortcut-v1` and `service-one-shot-laptop-controls-v1`,
  which serve `cyclePerformanceShortcut` and `applyOneShotLaptopControl`, the two
  requests a bound key sends
  ([Native Agent special keys](windows-native-agent-special-keys.md)); without
  them a bound key would be swallowed and its action refused;
- `service-live-readings-v1`, which publishes the verified `firmware.modelNumber`
  the Agent's decode reads.

Each of those writes behind its own write admission, unchanged.

## What is published

| Status | `specialKeyBindingsAccess` | `writableSpecialKeySlots` |
| --- | --- | --- |
| Verified exact RZ09-0581 state, and its confirmed Driver mode is active | `ReadWrite` (2) | M1 to M5 (31) |
| Anything else: Driver mode Normal or unknown, no confirmed state, an unverified status, a lost owner, or a build without the feature | null | `None` (0) |

## Managed source

- `ProductionLightingPort.CreateCapabilities`
  (`src/OpenBlade.Protocol/ProductionLightingPort.cs:121-126`):
  `ReadWrite` and `SpecialKeySlotSet.All` for an admitted port, otherwise null
  and `None`.
- The factory returns an admitted port only after `EnsureDriverModeAsync` reads
  Driver mode back (`ProductionLightingFactory.cs:231-245`; Driver mode enables
  the M1 to M5 reports, `ProductionLightingPort.cs:869-870`). Any open failure
  leaves null (`ProductionLightingSession.cs:961-990`).
- `WindowsVerifiedBladeDeviceProvider.cs:667-673` copies both members from the
  port's capabilities into the status.
- `Rz090528BrightnessLightingFactory.cs:228` publishes `ReadWrite` with
  `M1 | M2 | M3 | M4 | M5` for RZ09-0528, which is the same set as `All`.

The native equivalent of an open port is a verified exact state whose
Service-confirmed Driver mode (`keyboardDriverModeActive`) is true.
`Snapshot::sync_special_keys` recomputes the pair at every place that sets the
confirmed state or the Driver-mode member (`confirm`, `with_mailbox_read`,
`with_keyboard_driver_mode` and the mutation rebase), so the pair never outlives
the confirmation it follows. The compiled baseline record carries the
unconfirmed pair, and `capability_record::set_special_keys` is the only place
that publishes the managed pair. The native Service identifies exactly one
model: a confirmed state is a Reader of the exact RZ09-0581, so the record is
published for that model and no other, and RZ09-0528 has no native status.

## Deviations from managed

- Managed keeps the pair while its lighting port stays open. Native follows the
  confirmed Driver mode of the status, which a read refreshes and which the
  Service retains for 5 seconds after the last completed read
  (`RETENTION_WINDOW` in `mailbox_read.rs`). After that, or when a read finds
  the mode unconfirmed, native withdraws the pair and the Agent passes keys
  through until the next confirmation.
- Native has no separate "lighting port open" signal. The confirmed Driver mode
  on a verified state is the only retained evidence, and no new read or write
  was added for it.

## Verification

`capability_record.json` holds the `specialKeys` fragment. The managed vectors
`tests/data/capability-record-vectors.json` record it from the real
`ProductionLightingPort.CreateCapabilities` through the v92 codec
(`ServiceControlRuntimeTests.NativeCapabilityRecordVectors`: the `special keys`,
`special keys without lighting` and `every group` rows, which are managed's
open-port record), and the Rust tests replay every row. The Driver-mode gate is
pinned by `capability_tests` (confirmed, Normal, unknown, unverified, lost owner
and unavailable read). Regenerate the vectors with
`OPENBLADE_REGENERATE_NATIVE_CAPABILITY_RECORD_VECTORS` set to the vectors
directory.
