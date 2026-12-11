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

The feature implies `service-lighting-v1` and adds no request, no hardware
command and no write. It changes only the capability record the status
publishes. The Agent sends only requests the Service already serves
([Native Agent special keys](windows-native-agent-special-keys.md)), each behind
its own write admission.

## What is published

| Status | `specialKeyBindingsAccess` | `writableSpecialKeySlots` |
| --- | --- | --- |
| Confirmed exact RZ09-0581 state, lighting composition and the feature | `ReadWrite` (2) | M1 to M5 (31) |
| Anything else: no feature, no lighting composition, no confirmed state | null | `None` (0) |

Managed's source:

- `ProductionLightingPort.CreateCapabilities`
  (`src/OpenBlade.Protocol/ProductionLightingPort.cs`, `SpecialKeyBindingsAccess`
  and `WritableSpecialKeySlots`): `ReadWrite` and `SpecialKeySlotSet.All` when the
  exact model's lighting port is admitted, otherwise null and `None`.
- `Rz090528BrightnessLightingFactory`
  (`SpecialKeyBindingsAccess` and `WritableSpecialKeySlots`): `ReadWrite` with
  `M1 | M2 | M3 | M4 | M5`, which is the same set as `All`.
- `WindowsVerifiedBladeDeviceProvider` copies both members from the lighting
  port's capabilities into the status.

The native Service identifies exactly one model. A confirmed state is a Reader
of the exact RZ09-0581 (`OBSERVED_CAPABILITIES_MODEL`), so the record is
published for that model and for no other. A native status for RZ09-0528 does
not exist, so its slot subset needs no separate branch; it equals the set
published here. The `lighting` fragment of the capability record is taken under
the same condition (a confirmed state and the compiled lighting composition),
and the special-key fragment follows it, so the two cannot disagree.

## Verification

`capability_record.json` holds the `specialKeys` fragment. The managed vectors
`tests/data/capability-record-vectors.json` record it from the real
`ProductionLightingPort.CreateCapabilities` through the v92 codec
(`ServiceControlRuntimeTests.NativeCapabilityRecordVectors`: the `special keys`,
`special keys without lighting` and `every group` rows), and the Rust tests
replay every row. Regenerate with
`OPENBLADE_REGENERATE_NATIVE_CAPABILITY_RECORD_VECTORS` set to the vectors
directory.
