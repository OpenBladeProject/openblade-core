# Native exact-model contracts

`openblade-domain::model` holds one contract row for each of the 25 admitted
laptops: what each model's reviewed commands are, which values they take and
what the replies mean. The native Service still writes hardware on exact
RZ09-0581 (`1532:02E0`) only. The [RZ09-0528 capabilities](#rz09-0528-capabilities-and-profile-rules)
are built from its row, and no Service code calls them yet. Later stages add one
consumer at a time.

## Layout

| File in `rust/crates/openblade-domain/src/model/` | Area |
| --- | --- |
| `../model.rs` | The 25 rows, their identity and support basis, and `find`. |
| `wire.rs` | Transaction range, the profile byte of each getter, and which setters must echo. |
| `thermal.rs` | Presets and selector bytes, Custom levels, and the 0D/82 decode. |
| `fans.rs` | Fan range per preset, the live 0D/83 bound, and manual fans per power source. |
| `power.rs` | Charge limit, temporary full charge and local dimming. |
| `lighting.rs` | Keyboard transport, effects, frame geometry, logo storage and extra zones. |
| `features.rs` | HyperBoost, processor and graphics tuning, THX and the laptop controls. |
| `rz09_0528.rs` | What managed publishes for RZ09-0528, built from its row. Needs `profile-set`. |
| `served.rs` | The models and areas the native Service has writers for. |

- `find` needs the exact model number and the exact USB product ID. There is no
  default row and no nearest match.
- One name selects a model's entry in every file, so a row cannot mix models.
- `ObservedOnly` and `NotEstablished` are their own variants. Neither is a
  smaller form of a write.
- The default Fn layer and the Fan Stop contracts stay in
  `default_fn_layer::catalog` and `fan_stop::contract`. A row looks them up.

## A row never enables a write

`served::NATIVE_SERVED` is a separate list, with RZ09-0581 as its only entry. A
test pins its complete content. An entry is necessary for a native write and
never sufficient: the Cargo feature that compiles a writer, both package readers
and the writer's own per-write admission still apply. The existing RZ09-0581
writers keep their own admission and do not read the list. A stage that serves
another model adds that model and area in the same change as its reviewed writer.

## Source of the values

`WindowsNativeModelContractVectorTests` builds each managed port over an
in-memory session, asks it and records the answers in
`tools/openblade-windows-host/tests/data/native-model-contracts.json`, one fact
per line. It opens no device. To record a managed change:

```powershell
$env:OPENBLADE_REGENERATE_NATIVE_MODEL_CONTRACTS = "1"
dotnet test tests/OpenBlade.Protocol.Tests --filter "FullyQualifiedName~WindowsNativeModelContractVectorTests"
```

Without the variable the test compares and fails on any difference. Refused
requests are recorded too, as `Refused`, and `InEffect` marks one that needs no
write. The Rust test `model_contracts` rebuilds the complete record from the
tables, so a new recorded fact fails until the tables hold it. It also compares
the RZ09-0581 row with the constants the native Service already uses. The Fan
Stop facts need the `fan-stop` feature and are compared only with it.

The tables leave out five recorded facts that only RZ09-0581 and RZ09-0528
have: the playback-mute indicator, special-key access, lamp-array access,
lighting refresh rates and the observed preset per power source. The test pins
their values. `rz09_0528.rs` holds those of RZ09-0528.

## Differences that matter to a writer

- **Acknowledgement is per command.** On RZ09-0483, RZ09-0530 and RZ09-0484 the
  thermal setters accept a status-only reply, but 07/12 (charge limit) needs its
  exact echo. RZ09-0482 needs the echo everywhere except 07/0F.
- **"No charge limit" has three encodings.** RZ09-0581 and RZ09-0528 write and
  read `0x50` only. RZ09-0483, RZ09-0482, RZ09-0530 and RZ09-0484 write `0x50`
  and read any byte without bit 7 as no limit. The other models clear bit 7 and
  keep the stored limit.
- **Temporary full charge** starts and cancels over an enabled charge limit only,
  and starts on external power only.
- **A charge limit** is not written while temporary full charge is active. When
  07/8F cannot be read, RZ09-0581 and RZ09-0528 refuse the limit. RZ09-0530,
  RZ09-0484 and RZ09-0529 still take it, unless the charge was active when last
  seen. The other models have no temporary full charge and do not ask.
- **Selector 6** means Balanced on battery and Battery Balanced on external power
  on RZ09-0483 and RZ09-0482. A fan write on battery repeats it there
  (`Thermal::fan_selector`).
- **Unclassified external power** (`PowerSource::UnclassifiedExternal`) means that
  Windows reports external power and the adapter's completed reply names no known
  class. Every model takes its ordinary presets, Custom levels, maximum fans and
  fans there. The two battery presets, selectors 3 and 6, are refused. It must
  not be mapped to `PluggedIn`, which admits them.
- **Lighting variants choose the command.** `Lighting::setter` takes an
  `EffectRequest`, which carries the breathing colors and the wave direction.
  RZ09-0483, RZ09-0482, RZ09-0530 and RZ09-0484 set random breathing and the
  rightward wave with 0F/02, and the host renders one-color and two-color
  breathing and the leftward wave. RZ09-0328 sets random breathing with 0F/02 and
  one-color breathing with 03/0A, and refuses two colors. No other setting changes
  the command: the recorder asks for every direction, duration, region, color
  source and loop setting of each effect at three brightness levels and requires
  one answer.
- **RZ09-0528** reads the High CPU with Medium GPU pair and does not write it.
- **HyperBoost SKU check** refuses a listed character only. A SKU that is missing
  or too short passes, as in Synapse.

## RZ09-0528 capabilities and profile rules

`Capabilities::rz09_0528()` gives profile validation what managed admits for
exact RZ09-0528, as `Capabilities::rz09_0581()` does for RZ09-0581.
`model::rz09_0528::capability_record()` is managed's complete
`DeviceCapabilities` record for it, as the v93 status codec writes it. Both start
from the contract row, and the record takes the members they share from
`Capabilities::rz09_0528()`.

They describe the model and enable nothing. The Service still builds its
validator and its published record for RZ09-0581, and `served::NATIVE_SERVED` is
unchanged.

RZ09-0528 differs from RZ09-0581 in these ways:

- Fixed fans and curves end at 5000 RPM. A saved Maximum still carries 5400,
  managed's marker for Maximum on every model. Validation accepts the marker and
  the stored bytes keep it. A plain Fixed 5400 is refused when it is selected. One
  that was already saved survives an unrelated edit.
- Custom refuses High CPU with Medium GPU.
- An imported animation must target the RZ09-0528 key layout.
- Host frames run at 30 Hz only, and there is no playback mute indicator.
- The CPU power limit is observed, the CPU voltage offset is writable, and Windows
  Dynamic Lighting is observed.
- The THX stack is `rznb11`, and there is no microphone mute control.
- Fan Stop has source evidence and no trial evidence.
- The record lists the preset the firmware selects by itself on a power source
  (`observedPowerSourceBehaviors`): Battery Saver on battery, and Balanced with the
  inadequate-power warning on USB-C. RZ09-0581 lists none.

### Before a stage publishes the record

The record holds what the managed factories say about the model. A stage must
first remove the features it has no writer for, such as the CPU voltage offset.
Two members then depend on the running Service, and the native status already
applies both rules to the RZ09-0581 record:

- `supportsFanStop` is false in the record. When the model has Fan Stop evidence,
  as RZ09-0528 does, managed publishes it as true while the Fan Stop backend is
  available (`ServiceControlRuntime.ProjectFanStopStatus`).
- `gpuOverclock` is the model's policy and serves every GPU of the model. When the
  installed GPU's driver refuses clock offsets, managed publishes it as observed.

### The recorded vector

`tools/openblade-windows-host/tests/data/profile-capabilities-rz09-0528.json`
records the capabilities and the record from the production factories and
`WindowsVerifiedBladeDeviceProvider.ReadCapabilitiesAsync`.
It holds the profile members, the record, this model's own cases, and each case of
`profile-set-vectors-v28.json` that RZ09-0528 answers differently. To record a
managed change, set `OPENBLADE_REGENERATE_NATIVE_PROFILE_VECTORS` to that
directory and run the `NativeRz090528ProfileVectors` test. This is recorded
behavior. It claims no physical result for the native backend.

## The shared 07/0F byte

07/8F reads one Power Mode Control byte and 07/0F replaces all of it, for CPU
boost (`01`), maximum fans (`02`), temporary full charge (`04`) and local dimming
(`08`). `openblade_protocol::battery::power_flags` is its one decoder, and a byte
it rejects is an unread state. The rows take a byte it decoded.

`ModelContract::plan_maximum_fans`, `Power::plan_temporary_full_charge` and
`Power::plan_charge_limit` answer with `InEffect`, the byte to write, or
`Refused`. Both 07/0F plans share one rule: any other set bit refuses the write,
whatever it means. No table returns a raw 07/0F or 07/12 byte without them.

`openblade-domain` cannot depend on `openblade-protocol`. A test that sees both
compares them on all 256 bytes.

The managed Service and its port differ on one case: with the full-charge bit set
and no enabled limit, the port would cancel and the Service sends nothing. The
rows follow the Service. The native RZ09-0581 Service does not use this table and
still cancels there.

The managed port of RZ09-0581 and RZ09-0528 leaves four battery refusals to the
Service: a request already in effect, a limit during temporary full charge or
without a 07/8F reading, and temporary full charge on battery or without a limit.
The tables refuse them for every model, and the recorded rows of these two leave
those cases out.

## Maximum fans, manual fans and presets

On RZ09-0483, RZ09-0482, RZ09-0484, RZ09-0508, RZ09-0510 and RZ09-0509 the
maximum-fans bit overrides fan targets and stays set after Custom ends, so three
writers depend on each other:

- **Maximum fans** turn on over Automatic fans only. The plan takes the confirmed
  0D/82 reading, so a writer cannot leave the fan state out.
- **Manual targets** are refused in every preset while the bit is set or the byte
  is unread. `ModelContract::admits_manual_fans` takes the byte. A return to
  Automatic does not ask.
- **A change to another preset** clears a set bit first and is refused as a whole
  when any other bit is set with it. `Request::BeforePreset` plans that write.

RZ09-0483 and RZ09-0482 have one fan range for every preset and can keep manual
targets through a change. The other four need Automatic fans.

The plan decides the bit only. Three things stay with its writer:

- On every other model a preset change writes no 07/0F byte, so its writer does
  not call the plan, which answers `Refused` there.
- `InEffect` for the preset that is already set does not admit manual fans that
  the preset has no range for. Managed refuses that request.
- The plan does not see the fan targets. Before RZ09-0483 or RZ09-0482 keeps
  manual fans, its writer checks the stored 0D/81 targets against the range, as
  managed does.

## Not in the tables yet

Each slice below adds the fact and its recorded cases together with its writer.

| Fact | Slice |
| --- | --- |
| Local dimming Clear on RZ09-0510 and RZ09-0509: the 0D/8F mini-LED panel reading that admits it (bit `02`, and no bit above `04`), the byte it writes and its status-only reply. | Local dimming Clear (H1) |
| Setter profile byte. Every 0D setter sends profile `01`, also on the three models whose getters send `00`: RZ09-0483, RZ09-0482 and RZ09-0484. | Session parameters (F2) |
| Extra lighting writes. RZ09-0510, RZ09-0509 and RZ09-0529 need a random breathing write before a repeated Off and before new colors for the same breathing mode. RZ09-0509 also needs it before a new Static color. | Keyboard MCU lighting (E2), and RZ09-0529 zones (E4) |
| Preset changes under manual fans. Every source-reviewed model except RZ09-0483 and RZ09-0482 refuses them, and refuses to enter Custom, until the fans are Automatic. `Thermal::selector` does not ask. | Presets and Custom (B) |
| Custom from a battery preset on external power. RZ09-0530 and RZ09-0529 refuse it from Battery Saver. RZ09-0530, RZ09-0529, RZ09-0508, RZ09-0509, RZ09-0427, RZ09-0421 and RZ09-0423 refuse it from Battery Balanced. RZ09-0483, RZ09-0482 and RZ09-0510 take it from there. | Presets and Custom (B) |
| Fan writes and Custom changes while HyperBoost runs. Every model refuses the fan writes, and every source-reviewed model the Custom changes. On external power RZ09-0581 and RZ09-0528 leave HyperBoost for the requested Custom levels or preset. The fan rules take a preset, so a writer must refuse HyperBoost first. | Presets and Custom (B), fans (C) |
| Power sources that admit HyperBoost. On a source-reviewed model, unclassified external power admits neither entry nor exit. RZ09-0581 and RZ09-0528 can still leave HyperBoost there. | HyperBoost (G) |
| HyperBoost entry over other settings on RZ09-0483, RZ09-0482 and RZ09-0510. It takes manual fans and returns them to Automatic. It clears a set maximum-fans bit first and is refused when any other bit is set with it. | HyperBoost (G) |
