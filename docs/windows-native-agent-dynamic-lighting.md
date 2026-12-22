# Native Agent Windows Dynamic Lighting observation

The managed Session Agent tells the Service whether Windows Dynamic Lighting
can override OpenBlade's keyboard lighting (`ServiceLampArrayObservationLoop`
in `LampArrayObservation.cs`). The native Agent candidate runs the same role
when it is built with `agent-dynamic-lighting-v1`. The feature is off by
default. Its build records the marker `session-dynamic-lighting-v1`, and both
package readers (`native_package::capabilities` and `NativeArtifact.Inspect`)
refuse an image that carries the feature or the marker by name until a
packaging stage admits it. No stage selects it yet.

The role sends one request, `reportWindowsDynamicLightingAdvisory` with
`{modelNumber, advisory}`, which managed already sends. No IPC operation or
field is new. It opens no device, takes no LampArray priority and changes no
Windows setting. The Service half is `service-dynamic-lighting-v1`; see
[Windows Dynamic Lighting advisory](windows-native-lighting.md#windows-dynamic-lighting-advisory).

Native paths are
`tools/openblade-windows-host/src/session_native/lighting/dynamic_lighting/`
for the role, `rust/crates/openblade-platform-windows/src/dynamic_lighting.rs`
for the two Windows queries, and
`rust/crates/openblade-domain/src/dynamic_lighting.rs` for the listed models
and the classifier.

## Behavior

- Eligible while the status says `DeviceVerified`, this session controls it
  (`ControlAccess` Active), and `Firmware.ModelNumber` names a listed laptop:
  RZ09-0528, RZ09-0529, RZ09-0509, RZ09-0510 or RZ09-0530, each with its exact
  product ID.
- An observation counts the exact laptop's LampArrays among the interfaces
  Windows has present, then reads **Use Dynamic Lighting on my devices**
  (`HKCU\Software\Microsoft\Lighting`, `AmbientLightingEnabled`). A missing
  value is the Windows default, on.

  | Setting | Exact arrays | Advisory |
  |---|---|---|
  | Off | any | Off |
  | On or not configured | 0 | Off |
  | On or not configured | 1 | May control |
  | On or not configured | 2 or more | none, nothing is reported |

- It observes when a laptop becomes eligible and every 30 s after, and reports
  only an advisory that differs from the published one. A restarted Service or
  a user change publishes Unknown, so the next observation reports again.
- A failed enumeration, setting read or request reports nothing and is tried
  again after 5 s. A value of another registry type is a failure, never a
  guess. A report the Service answers with anything but Stored waits for the
  next 30 s observation, as in managed.
- A reconnect, an unreadable status, or a session that no longer controls the
  laptop ends the observation at once. The first two also forget the published
  advisory. What was observed for an earlier connection or model is dropped,
  not sent.
- Losing the Agent's origin ends the role.

## Reading LampArrays without WinRT

Managed enumerates with a WinRT `DeviceWatcher` over
`LampArray.GetDeviceSelector()` and opens each array with
`LampArray.FromIdAsync`. The offline cargo registry has `windows-sys` 0.61.2
and `windows-link` only. `windows-sys` carries no `Windows.*` type and no WinRT
activation, and there is no `windows` or `windows-core` crate.

The advisory needs no WinRT. The selector that
`Windows.Devices.Lights.dll` holds is: enabled interfaces of the HID interface
class with usage page 0x59 and usage 0x01. Native reads the same interface
properties through SetupAPI, with the vendor and product IDs, as managed's own
`WindowsLampArrayInterfaceSource` does. Reviewed source:
`Windows.Devices.Lights.dll` 10.0.26100.3624, SHA-256
`9FE5F21EDCBED82A36A250E494D765FC62F67A50F6547A494F92F56F232A14DA`, the
selector string.

## Differences from managed

- **An exact array counts as connected when Windows has its interface present
  and active.** Managed also needs `FromIdAsync` to open it and `IsConnected` to
  be true. With the switch on and one exact array present, native reports May
  control where managed:
  - reports nothing and retries after 5 s, if the open throws;
  - reports Off, if the open returns null;
  - reports nothing, if `IsConnected` is false.

  In each case native tells the user that Windows can override the lighting,
  where managed says nothing or Off.
- An array that Windows does not identify fails an observation that found no
  exact one, as an array managed could not open does.
- The observation's diagnostics carry the number of exact arrays. The lamp
  count, kind, geometry digest, `IsEnabled` and `IsAvailable` of managed's
  trace need an opened `LampArray`, and no decision reads them.
- A failure that repeats is one diagnostics line until an observation
  succeeds. Managed traces each.

## Left managed-only

- The developer probe `--probe-dynamic-lighting-identity`
  (`DynamicLightingIdentityProbe.cs`) and the LampArray geometry comparison.
  Both need WinRT activation. Closing the gap takes a vendored, pinned
  `windows-core` with the `Windows.Devices.Lights` and
  `Windows.Devices.Enumeration` bindings. It is worth it only if a decision
  ever needs `LampArray.IsAvailable`; the advisory does not.

## Tests

`tests/data/dynamic-lighting-agent-vectors.json` is recorded from the managed
eligibility, classifier, codec and loop by
`ServiceLampArrayObservationLoopTests.NativeVectors` and replayed by
`dynamic_lighting/tests.rs`. The Windows queries are tested over scripted
interfaces and registry results.

## Not validated

Nothing here has enumerated a real LampArray, read a real user's setting or
reached a real Service. The native Service admits only RZ09-0581, which has no
listed LampArray, so the role stays idle there. End-to-end validation needs a
native Service on a listed model: turn the Windows switch off and on, switch
users, and restart the Service.
