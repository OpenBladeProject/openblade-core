# Developer guide

Use this guide to build, test, and work on OpenBlade. Read
[AGENTS.md](../AGENTS.md)
before changing hardware, IPC, setup, or process boundaries.

For bounded refactor priorities and autonomous delivery criteria, see the
[maintainability roadmap](maintainability-roadmap.md).

For the proposed portable core and its shared test baseline, see
[Rust migration boundaries](rust-boundaries.md).

## Architecture

```mermaid
flowchart LR
    Tray["Tray<br>WinUI 3, user session"]
    Agent["Session Agent<br>Raw Input and user APIs"]
    Service["Service<br>LocalSystem"]
    Windows["Windows session APIs"]
    Blade["Razer Blade firmware"]

    Tray <-->|"typed service IPC"| Service
    Tray <-->|"display IPC"| Agent
    Agent <-->|"typed service IPC"| Service
    Agent -->|"display, audio, and input"| Windows
    Service -->|"validated HID reports"| Blade
```

| Area | Responsibility |
| --- | --- |
| `OpenBlade.Contracts` | Versioned service IPC, profiles, capabilities, and device state |
| `OpenBlade.Protocol` | Report encoding, fixtures, checksums, admission, and HID transport |
| `OpenBlade.Service` | Hardware ownership, automation, configuration, and named-pipe server |
| `OpenBlade.Session` / `OpenBlade.SessionAgent` | Current-user display, input, audio, and streamed-lighting work |
| `OpenBlade.Display` | Display discovery and Windows refresh rate, HDR, and color profile changes |
| `OpenBlade.Platform` | Windows NVIDIA GPU activity counters, GPU-app cleanup, and processor efficiency policy |
| `OpenBlade.Tray.Core` / `OpenBlade.Tray` | Presentation policy and the WinUI 3 tray interface |
| `OpenBlade.Deployment` | Manifest parsing and signature verification for enrolled local-development deployments |
| `OpenBlade.Setup` | Transactional install, repair, shutdown, and uninstall |
| `OpenBlade.Capture` / `OpenBlade.FirmwareSmoke` | Developer-only protocol and firmware validation |
| `OpenBlade.DeploymentBroker` / `OpenBlade.DeploymentClient` | Local-development installation of locally built payloads, after explicit enrollment |

[AGENTS.md](../AGENTS.md) contains the full codebase map and engineering
constraints. [VERSIONING.md](../VERSIONING.md) defines product, schema, and IPC
compatibility policy.

## Hardware safety model

OpenBlade fails closed when identity, evidence, or state cannot be confirmed.

- Only the active physical console user can change hardware. Remote Desktop
  sessions are read-only, and writes fail closed when no console session is
  attached.
- Battery and firmware changes affect the physical laptop regardless of which
  user requests them.
- The LocalSystem service is the only process that owns the laptop control HID
  handle, and it serializes every hardware operation.
- The protocol layer encodes validated 90-byte Razer reports. Service IPC
  exposes typed operations only; there is no raw-command endpoint.
- Physically validated writes retain their reviewed command and confirmation
  contracts. Source-reviewed setters use separately reviewed, pinned upstream
  definitions with decoded baselines and independent readback. Both retain fresh
  exact-device and controller checks.
- Temporary pipe, enumeration, or read failures preserve the last confirmed UI
  state, but every write performs fresh identity and safety checks.
- Competing Razer controllers block affected operations. Verified
  [Synapse Blade Blocker](synapse-blade-blocker.md) installations can coexist
  with OpenBlade. OpenBlade never stops other controllers automatically.
- [Unexpected service-exit recovery](service-crash-recovery.md) uses the
  bounded SCM policy, observes fresh exact-device state, and resumes only
  eligible OpenBlade-owned producers.

Production admission is scoped to the exact Razer product name and HID identity.
The service reads the BIOS manufacturer and product name to choose which
admitted model to verify, then checks only that model's exact identity. SKU and
BIOS version are optional diagnostic metadata: configuration variants are not
rejected by SKU, and a missing, unreadable, or disagreeing BIOS version does not
block admission. Hardware-specific backends retain their own device and driver
checks. BIOS and EC versions remain evidence provenance; an untested BIOS is
admitted and reported as model-scoped. HyperBoost on RZ09-0482 and
RZ09-0483 additionally checks its reviewed minimum MCU version before entry;
see [source-reviewed support](experimental-blade-support.md). Only an identity
that explicitly pins exact versions checks SKU and BIOS version. Developer
validation tools are kept outside the installed product, may pin an exact BIOS
version for reproducibility, and their local artifacts are never production
admission artifacts.

Source-reviewed supported profiles are recognized automatically by `ExperimentalBladeFactory`
and use `ExperimentalBladePort` with their own bounded capabilities and source
provenance. They have no Settings consent switch or release-channel gate.
Pre-releases are the testing route, not a new hardware-admission rule. The
[source-reviewed support guide](experimental-blade-support.md) lists the nine exact
models and remaining physical validation. Each profile admits only its own reviewed commands; the
[four added 2024/2025 models](source-reviewed-blade-models.md) have narrower initial
thermal and battery controls and no admitted lighting or driver integration. The Blade 16 (2023) also admits typed uniform
host-rendered frames; it does not use another model's key map or brightness
driver. Source review and physical validation remain separate evidence statuses.

When an admitted laptop's exact Razer driver stack is already present,
OpenBlade can use it for the native Windows brightness flyout. RZ09-0581 and
RZ09-0528 have separate, model-specific stacks. WMI remains the fallback. See
the [Razer driver package notes](razer-brightness-driver-package.md) for the
validation and redistribution limits.

The [optional THX audio integration](thx-audio.md) uses trusted, model-bound
`rznb12` APIs on RZ09-0581 and `rznb11` APIs on RZ09-0528/RZ09-0530. The
[legacy integration](thx-legacy-interface.md) offers a manual spatial toggle on
RZ09-0482/RZ09-0483/RZ09-0484 with an admitted installed stack. Both are off by
default and use current-user audio IPC rather than the laptop HID transport.
RZ09-0581 has physical read/write/readback and restoration evidence; the THX
guides distinguish that evidence from other models and unvalidated fresh setup.

## Direct fan-entry validation

The developer-only RZ09-0581 validator tests Performance/Automatic to fixed
5400 RPM using the reviewed manual-state and target commands, without a
Balanced preparation write. First save the installed service state and confirm
Performance/Automatic on full-power AC. Stop the installed tray, Session Agent,
and service before running the validator so it is the only control-HID owner.

```text
OpenBlade.Capture validate-direct-fan-entry --confirm-target RZ09-0581:1532:02E0:<current-bios>
```

Use the observed BIOS value in the confirmation; it is recorded as provenance.
The validator checks identity, controller and owner absence, and full-power AC,
confirms paired manual state and settled RPM, then restores and confirms the
exact saved Performance/Automatic pair. AC and owner admission are renewed
before every apply and restoration command. A failed or ambiguous submission
or paired read stops further writes and reports unresolved restoration.

Restart the installed components after confirmed restoration and verify the
original profile and overrides. If startup already restored them, confirm that
state read-only; otherwise restore the saved override through typed service IPC.
This test confirms direct entry and exit; generic manual readback does not
establish that the Performance preset remains effective while manual fans are
active. See the [recorded physical result](direct-fan-transition-validation.md).

The separately authorized [Battery Saver 1,500 RPM experiment](battery-saver-low-fan-validation.md)
uses a named developer-only probe with independent stored-target and actual-RPM
readback. Its recorded result preserves the installed fan ranges.

### Other direct-transition checks

The same stopped-service ownership rules apply to these named developer checks:

```text
OpenBlade.Capture validate-direct-thermal-transition <manual-targets|manual-custom|manual-hyperboost> --confirm-target RZ09-0581:1532:02E0:<current-bios>
OpenBlade.Capture validate-direct-battery-off protection-off-drift --confirm-target RZ09-0581:1532:02E0:<current-bios>
OpenBlade.Capture query-direct-thermal-state
```

Each thermal check saves a confirmed Balanced/Automatic baseline and prepares
manual 5400 RPM. `manual-targets` changes only the speed targets to 4000 RPM and
back to 5400 RPM. The other checks enter Custom/Automatic with the saved CPU/GPU
levels or HyperBoost directly from manual state. They restore the saved thermal
pair; Custom also verifies unchanged saved levels. HyperBoost requires confirmed
pad absence and full-power AC before every setter, and tests only the immediate
transition, without sustained load.

The battery check requires confirmed protection at 80% with temporary full
charge disabled, changes the limit to 70%, turns protection Off directly, then
restores the saved 80% state. Every setter receives fresh admission; submission
or readback ambiguity stops further writes. These checks validate protocol
transitions, not production profile reconciliation or hidden power limits.
## Diagnostics exports

Failure details must survive every result, exception, process and status
boundary. A generic UI state such as `Failed` is presentation, not a complete
diagnostic. Use `DiagnosticFailure` for the component, operation, stage, reason,
exception type, HRESULT, native or process exit code, complete inner/aggregate
exception details and possible submission. Messages and thrown stack locations
are retained after account-path and credential redaction. Limits and omissions
are explicit. Preserve
the original failure when cleanup adds another; diagnostic metadata never
authorizes a retry, recovery write or hardware capability.

The standard export includes `snap-tap.json` with cached runtime state or an
explicit status-read failure. Worker and supervisor failures are matched to
their process and attempt before publication, so stale helper output cannot
replace the current failure. SnapTap records terminal failures through its
existing background status writer, without per-key logging. Battery report
and unexpected Session Agent dispatch failures retain the same bounded
metadata in `OpenBlade.SessionAgent.log`; THX diagnostic failures retain it in
`thx-audio.json`.

`diagnostic-export.json` lists included, absent, unrequested and failed
supplements, including per-log sizes and partial reads. Unreadable logs are
reported individually; oversized logs contribute their newest 1 MiB. Logs retain
four 1 MiB generations per component; exports collect up to 128 files and 64 MiB.
The payload inventory and limits are in `diagnostic-inventory.json`; see
[diagnostic coverage](diagnostics-coverage.md). The identity-only export still saves its exact selected evidence
without these supplements. Test both the original failure and its exported
representation when adding a new failure boundary.

Use **Export diagnostics** in the tray to collect device-verification evidence.
The ZIP's `device-verification.json` contains the latest service probe and the
most recent failure from the current service run, with timestamps. A successful
probe after recovery does not erase the earlier failure.

Each attempt records its stage, classification, and a readable reason. Host
identity failures identify the failed platform or registry check and its
expected and observed values. `observedSku` retains available SKU metadata after
host admission. HID failures include candidate-open errors and
identity-match counters. `usedRecentlyVerifiedDevice` shows when the service
preserved a recently verified device through a transient probe failure.

`device-verification.json` comes from cached evidence; export does not probe
the device again for it. Before the first
probe, both attempts are `null`. Identity values use the export's sensitive-token
redaction; exception evidence contains only the type and error code. Device
paths, serial numbers, exception messages, and raw HID reports are not collected
by this verification record. The USB IDs in `device.json` identify the catalog
model and do not establish successful HID verification.

When the latest probe read a BIOS manufacturer or product name that matches
neither the physically validated nor source-reviewed exact-model catalogs, the service status sets `UnsupportedLaptop`. Registry read
failures, platform failures, firmware blocks, and failed checks on an admitted
model leave it false. The tray then
shows **This laptop isn't supported yet** with **Help add support**. That action
uses the same export, keeps only `versions.json` and `device-verification.json`,
saves them as `OpenBlade-identity-report.zip` without tray logs, and opens the
support guide in the browser. `device.json` is left out because it has a serial-number field.

If device controls are disabled after identity verification succeeds, check
`configuration.json`'s `status.message` and `command-results.json`. Protocol
failures identify the rejected battery or thermal query and its validation
category. Thermal diagnostics distinguish each channel from channel agreement
and custom CPU/GPU settings.

A failed typed state getter leaves only its dependent control group unknown.
Battery protection and temporary full charge share one battery baseline;
performance, fan mode and HyperBoost share the thermal baseline. Remaining
getters continue only after successful disposal and native retirement, on a
freshly admitted session. Status, checksum, correlation, length, native I/O and
exchange deadline failures retain their actual category; failed replies never
supply state or default values. A later successful observation restores the
available controls.

Identity, interface selection, competing controllers, cancellation, unretired
native work and ambiguous writes remain fail-closed safety boundaries. Every
write still requires fresh admission and its own confirmed dependencies.
Optional NVIDIA observations preserve the current managed confirmation without
repeating thermal queries. Tray startup does not wait for the optional sign-in
registration query; display, audio and other Session Agent observers keep their
existing independent failure handling.
`firmware-queries.json` retains results from supported firmware state queries
on physically validated and source-reviewed models. Each query and selector has its own
latest observation, first and last failure, and last failure with a reply.
Successful recovery, port disposal and ordinary log rotation do not erase
that failure evidence. The collection lasts for the current service run;
export before restarting the service.

Replies are exported as bounded hexadecimal payloads after envelope,
correlation, status and length validation. Decoder and exact-model admission
rejections retain those payloads, including unrecognized adapter replies.
Transport and framing failures retain typed failure details instead of an
untrusted response. Serial queries, device paths and full HID reports are
excluded. Exporting makes no additional hardware requests and does not change
write admission.

`hid-descriptors.json` lists the static HID descriptor capabilities of the
recognized model's exact USB VID/PID: each collection's interface (`MI_xx`) and
collection (`Colxx`), usage page and usage, input, output and feature report
lengths, and the input button and value caps per report ID (usage page, usage
or usage range, bit field, and for values bit size, count and logical range).
It gives report geometry for models without a reviewed keyboard MCU image. The
service reads it through zero-access handles and preparsed descriptor data
only: it reads no input report, sends no report, and does not contend with the
control handle or keyboard input. Device paths, instance IDs and serials are
not recorded. A collection that disappears or fails to read keeps its
`OpenFailed` or `ReadFailed` status with the error code. This is descriptor
metadata, not a traffic recording, and admits no capability.

For adapter classification, use the [pinned Synapse wattage definitions](synapse-adapter-wattage.md)
first. The reply contains both connected and recommended wattage; insufficient
power does not identify a connector. Use retained diagnostics when vendor data
is missing or a device's reply does not match it.

Source-reviewed devices also export `experimental-support.json` with source
provenance, write-pause state, and the last 32 typed command-stage observations,
alongside cached telemetry. Exports remain local until a user shares them.
Collect diagnostics before choosing **Resume laptop controls**. Recovery
drains the old session, rechecks identity and authority, then reads and reconciles
current state without sending a setter or replaying the uncertain request. A new
lighting choice releases the old lighting hold; unrelated profile edits do not.
See the [tester workflow](experimental-blade-support.md#send-a-useful-test-report)
for baseline and follow-up reports. The [source-reviewed implementation reference](experimental-blade-reference.md)
records model identities, command limits, and pinned source provenance.

## Build and test

You need Windows 11 x64, the .NET 10 SDK, rustup with the toolchain pinned in
`rust/rust-toolchain.toml`, and Visual Studio C++ x64 Build Tools with a Windows
SDK. Add Cargo's bin directory to `PATH`. Ordinary .NET builds now compile and
copy the required native core; see [Rust development](../rust/README.md).

```powershell
dotnet restore OpenBlade.slnx -p:NuGetAudit=false
dotnet build OpenBlade.slnx -p:NuGetAudit=false --no-restore
dotnet test OpenBlade.slnx -p:NuGetAudit=false --no-build --no-restore
```

The build treats warnings as errors and uses deterministic assemblies. Tests
cover protocol encoding, device admission, IPC, service behavior, presentation
policy, setup transactions, and release-payload boundaries.

The sanitized legacy fixtures required by those tests are stored in
`evidence/legacy-captures`, with their original paths, source revision, and
SHA-256 hashes recorded in `evidence/provenance.json`. A normal clone needs no
private repository access. New protocol semantics come from the exact model's
Synapse files, MCU firmware and BIOS images, pinned by version and SHA-256.

## Publish and install

Create the installer and production artifacts:

```powershell
.\build\Publish.ps1
```

The pinned Windows Desktop Runtime installer is cached under
`%LOCALAPPDATA%\OpenBlade\BuildCache\Prerequisites` and reused across worktrees.
Each build verifies its SHA-512 and Microsoft signature before staging it. An
invalid cache entry is downloaded again; changing the runtime pin uses a new
entry. `-DotNetRuntimePath` supplies an explicit installer instead of the cache.

- Graphical installer: `artifacts\win-x64\OpenBlade-Setup.exe`
- Normal installation: double-click the graphical installer; do not use
  **Run as administrator**
- Uninstall: use Windows Settings or the graphical installer; saved profiles
  and preferences remain unless explicitly purged
- Quiet installation: setup does not launch OpenBlade; the caller must start
  `OpenBlade.Tray.exe` from its original normal-integrity process and confirm
  that the Tray and Session Agent are running
- Microsoft Store quiet installs still lack the caller-owned relaunch above;
  see the [submission notes](microsoft-store-submission.md) and the original
  [launch-gap report](https://github.com/OpenBladeProject/openblade-core/issues/25)

See [build, installation, and Nightly releases](build-install-and-nightly.md)
for development revisions, recovery commands, signing, Store constraints, and
installer troubleshooting.

### Nightly builds

- Built from committed `main` only when a maintainer starts the workflow manually
- Prepared as draft GitHub prereleases with the installer, checksum, metadata,
  and exact-commit changelog snapshot
- Published after the generated changelog PR is reviewed and merged, then
  **Finalize Nightly** is run on `main` with the draft's exact tag; see the
  [Nightly workflow](build-install-and-nightly.md)
- Offered in the app only when the **Nightly** update channel is selected
- Test builds, not stable releases; unless release signing is connected, the
  installer is expected to report `NotSigned`
- Verify the installer against its included SHA-256 file

## Hardware development

`OpenBlade.Capture` provides typed target checks, read-only queries, fixture
validation, and explicitly named reversible validation commands. It has no raw
command mode.

```powershell
dotnet run --project src\OpenBlade.Capture -- target
dotnet run --project src\OpenBlade.Capture -- scan
dotnet run --project src\OpenBlade.Capture -- query-fan-rpm
dotnet run --project src\OpenBlade.Capture -- validate path\to\fixtures.json
```

### Power Mode Control and local dimming

`07/8F` (get) and `07/0F` (set) are Synapse's Power Mode Control, a shared
bitmask:

| Bit | Meaning |
|---|---|
| `0x01` | CPU boost |
| `0x02` | Max fan speed |
| `0x04` | One-time full charge ("Allow system to fully charge once") |
| `0x08` | Local dimming |

A read-only inspection of the installed Synapse 4 code found this reply decoder
in Synapse's shared Blade device code (`rzDevice25`), not only in RZ09-0581
code. Synapse changes one bit at a time with read-modify-write. In the inspected
code, its local dimming action writes `0x08` on Blade series 10 to 12 and
toggles Windows HDR on other series. Recorded evidence covers less: the
RZ09-0581 shows `00`, `04` and `08` in the field and in local tests, while the
RZ09-0528 evidence shows only `00` and `04`. The other bit meanings come from
Synapse's code, not recorded evidence.

On the RZ09-0581, Synapse follows Windows HDR while it runs: turning HDR on sets
`0x08`, turning it off clears it, and the bit stays set after Synapse exits.
This happens even though the OLED panel has no local dimming hardware. Evidence
is in
[firmware-validation-rz09-0581-mcu-1.7.md](firmware-validation-rz09-0581-mcu-1.7.md).

Because the decoder is shared, OpenBlade applies the same rules to every model
that reads `07/8F` or writes `07/0F`, in production and in developer validation
runs:

- Any one-byte value made of the four bits decodes, and temporary full charge is
  bit `0x04`. Undefined bits (`0x10` to `0x80`) and other lengths are rejected,
  and the rejected bytes stay in diagnostics.
- Before every `07/0F` write, read `07/8F` freshly in the same write session.
  Temporary full charge requires `00` or `04`; otherwise nothing is sent and
  the product names the other settings that are on. Developer validation reports
  the refusal as `EnableFailed` or `CancelFailed`. Reviewed full-charge writes
  remain limited to bare `00` and `04`.
- Source-reviewed Maximum Fans on `029F`, `029D` and `02A0` uses `00` and `02`
  writes backed by upstream or exact Synapse source. Its fresh guard refuses CPU boost, temporary full charge, or
  local dimming bits, so replacing the byte cannot clear another enabled option.
  This does not admit combined writes or a local dimming control.

When you admit a model, check its panel:

- **OLED, or no local dimming hardware** (the RZ09-0581 today): don't offer a
  local dimming control. Read `0x08` and leave it untouched.
- **Mini-LED with local dimming**: offer an explicit **Clear** action, shown
  only while `0x08` is set. Use the reviewed payloads: write `00`, or `04` when
  full charge is on, so only `0x08` changes. Confirm by readback, and refuse if
  `0x01` or `0x02` is set. Gate it on that model's exact identity and panel
  evidence, for example its mini-LED resolution reading. Don't clear the bit
  automatically, since it may be a real display setting. Any other combined
  payload needs exact-model source review and reversible validation first.

Current admissions:

- RZ09-0510 (`02B7`) and RZ09-0509 (`02B8`) offer Clear. The panel gate is
  Synapse's `getSKUHardwareConfiguration` `0D/8F` (`[1,13,143]`): bit `0x02` is
  `Mini_LED_Resolution`, and Synapse shows its toggle only for
  `Mini_LED_Supported`. OpenBlade reads `0D/8F` once per device to decide whether
  to offer Clear and keeps a successful reading; a failed read is remembered and
  leaves the control unoffered, and a later failure never withdraws an earlier
  confirmed reading. On RZ09-0510 the display mode read below may ask again. Every Clear reads `0D/8F` again. A reply with a bit outside
  the reviewed `0x07` mask is rejected. The Clear then reads `07/8F` through the
  shared decoder, writes `current & 0x04` once and requires an exact readback.
  A possible submission without that readback pauses experimental writes with a
  local dimming obligation: recovery reads `07/8F` and reports the real bit, and
  a failed read keeps the pause. The write is never replayed. Clear sends only
  `00` or `04` after the guard refused `0x01` and `0x02`, so it skips the thermal
  external-power gate. The optional `07/8F` state read is isolated: a failure
  leaves only local dimming unknown and later state reads skip it until a Clear
  or recovery reads `07/8F` again. The shared rules are in `LocalDimmingProtocol`.
- Bit `0x01` is a firmware flag OpenBlade never writes; it is not the Custom CPU
  Boost level. With `0x0A` (Maximum Fans and local dimming), Clear refuses
  because of Maximum Fans, and the Maximum Fans and Balanced writes refuse
  because of local dimming. Turn off Maximum Fans or local dimming in Synapse.
- RZ09-0530 (`02C5`), RZ09-0528 (`02C6`) and RZ09-0581 (`02E0`) report local
  dimming as `ObservedOnly`: Synapse sets `0x08` to follow Windows HDR on these
  models.
- Turning local dimming on is not admitted on any model.

Source pins are in
[the observed-feature review](../evidence/source-reviewed-blades/2026-11-20-observed-features-and-local-dimming.json).

### GPU mode and native panel mode

`DisplayModeProtocol` holds the exact-model table for these read-only queries,
and the port refuses any query the table doesn't list for the model:

| Query | Models | Purpose |
| --- | --- | --- |
| `0D/89` | All nine | GPU mode |
| `0D/8A` | RZ09-0330, RZ09-0421, RZ09-0423, RZ09-0427, RZ09-0529 | Whether to name NVIDIA Control Panel. Synapse uses fixed values on the other four. |
| `0D/8F` | RZ09-0484, RZ09-0510 | Bit `0x02` (mini-LED) admits the panel mode. A confirmed reading is kept, and RZ09-0510 shares it with local dimming. |
| `0D/8E` | RZ09-0484 and RZ09-0510 with that bit, RZ09-0529 | Native panel mode |

The service reads them at the end of an observation, once per verified device and
once after resume. An unexpected reply makes that value unknown. After a failed
or incomplete read, known values stay and only missing ones are filled in while
the service tries again, up to three attempts in separate observations. If the
last attempt is still incomplete, every value it didn't read becomes unknown.
None of this pauses writes.

Each attempt is canceled after two seconds, including its device lock, session
open and current exchange. A change waiting for the device is therefore held up
by at most two seconds plus the time Windows takes to finish the canceled
request. No new query starts once low power or shutdown begins, and that
interrupted read doesn't count as an attempt.

The setters `0D/09` and `0D/0E` are known but have no code path. Before adding one,
answer the open questions in
[the source review](../evidence/source-reviewed-blades/2026-12-22-gpu-and-panel-mode-readouts.json),
above all how to recover when the display stays dark.

### RZ09-0581 lighting cadence validator

The RZ09-0581 cadence validator measures whether the admitted `1532:02E0`
matrix transport can sustain progressive 30, 45, and 60 Hz writes. Stop the
OpenBlade service first, substitute the laptop's admitted BIOS version, and
choose a directory for the sanitized timestamped JSON and Markdown results:

```powershell
dotnet run --project src\OpenBlade.Capture -- `
  validate-rz09-0581-lighting-cadence `
  --confirm-target RZ09-0581:1532:02E0:4.00:000C:0001:375 `
  --rates 30,45,60 --pattern tidal --brightness 100 --seconds 15 `
  --output .\lighting-cadence-results
```

`--rates 30,45,60` is an exact, ordered confirmation of the fixed validation
plan; subsets, reordering, and other rates are rejected before hardware opens.

Choose `marker` for a Spectrum base with a 12-bit per-frame counter suitable
for high-speed video, or `tidal` for the fixed five-second green/blue Tidal
motion used for direct operator comparison across the three rates.

The run replaces the current keyboard effect. That unknown pre-test effect
cannot be read or restored; a healthy run finishes at the explicitly confirmed
Static green baseline.

This validates host-to-keyboard transport completion and records operator
confirmation of visible stability. It does not measure the LEDs' exact optical
refresh rate. Each stage also records the validator process's CPU time across
the measured window. Developer-only phase timing splits each successful
end-to-end write into queue wait, the strict competing-controller check, native
submit-to-completion, managed completion handling, and residual host work. The
frame-budget p99 gate excludes only the strict validator guard when every
completed frame has exactly one aligned, nonnegative phase attribution.
Completion ratio and maximum gap are independent end-to-end gates; achieved
rate and skipped-frame count remain end-to-end diagnostics reflected in
completion. Any missing, extra, or over-attributed phase timing disables guard
subtraction and falls back to complete end-to-end write timing.
The validator retains strict per-write controller checks throughout each stage;
it does not switch to the production Advisory policy during measurement.

`singleLogicalProcessorPercent` treats one fully occupied
logical processor as 100%; `wholeMachineCapacityPercent` divides that value by
the recorded logical-processor count, matching Task Manager's process-wide
normalization. Near each deadline, the developer tool uses a process-local
precision wait instead of changing the Windows timer period, so its CPU result
measures the validator's intentional spin-wait cost rather than the installed
service's `Task.Delay` scheduler. If a write outcome is indeterminate, the
validator stops without retrying or restoring lighting and reports that manual
recovery is required.

### Firmware-update smoke workflow

Recorded validation: [RZ09-0581 MCU 1.7.0.0](firmware-validation-rz09-0581-mcu-1.7.md).

The installed-product firmware workflow starts with a read-only baseline:

```powershell
.\scripts\Test-FirmwareUpdate.ps1 -Phase Baseline
```

New protocol semantics come from the exact model's Synapse files, MCU firmware
and BIOS images, pinned by version and SHA-256. Keep vendor binaries, serial
numbers, user paths, and unsanitized payloads out of the repository. Preserve
the saved state and verify its restoration after every authorized write.

## Keyboard lighting file format

Users can write and share data-only `.oblight` presets for effects already
supported by their laptop. The same importer accepts Razer `.chroma` version 1
keyboard files. Uniform files convert losslessly; classic Keyboard per-key
animations use a bounded, exact-model logical-key projection on the validated
RZ09-0581/RZ09-0528 layouts and the source-reviewed RZ09-0484 layout. Unsupported
colored cells are reported, and per-key KeyboardExtended files are rejected
instead of cropped. Open **Labs** in the sidebar and choose **Import a lighting
preset** to jump to the importer under **Lighting â†’ Keyboard**. The versioned
format, schema, compatibility rules, and example are in
[`keyboard-lighting-file-format.md`](keyboard-lighting-file-format.md).

## Contributing

CI selects affected builds, tests, and contract checks for pull requests and
pushes to main. Draft and ready pull requests use the same rules. Known test
project files select their owning suite; production project metadata, shared
build inputs, and unknown changes require full validation. Installer and Store
checks run when packaging or its dependencies are affected.

Manual CI runs and the weekly Sunday run at 00:00 UTC validate the full solution,
build contracts, and installer. Release builds also retain full validation.
The weekly run uses a separate concurrency group so a main push cannot cancel it.

The RZ09-0528's separate saved and live CPU tuning paths, admission status, and
attended validation are described in
[`rz09-0528-cpu-tuning.md`](rz09-0528-cpu-tuning.md).

Keep changes narrow, add focused tests, and run the affected project tests
before the full solution. Hardware support is not complete until its
read/query, apply, readback, and restoration workflow has passed on the exact
target.

Commits follow Conventional Commits. Version and migration rules are in
[VERSIONING.md](../VERSIONING.md). Resource keys, fallback behavior, and the
pseudo-localization review workflow are in [localization.md](localization.md).

## SnapTap input helper

The opt-in A/D priority feature offers Windows-hook and Razer-driver input
methods. Users choose the method separately for SnapTap and the function row.
One supervised current-user driver helper owns the selected A/D and F1â€“F12 hook
set. See [keyboard input methods](keyboard-input-backends.md) for selection and
[SnapTap](snap-tap.md) for driver setup, admission, ownership and recovery.
