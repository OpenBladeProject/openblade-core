# Native exact-model contracts

`openblade-domain::model` holds one contract row for each of the 25 admitted
laptops: what each model's reviewed commands are, which values they take and
what the replies mean. The native Service still writes hardware on exact
RZ09-0581 (`1532:02E0`) only. No native code reads the rows yet; later stages
add one consumer at a time.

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

Without the variable the test compares and fails on any difference. The Rust
test `model_contracts` rebuilds the complete record from the tables, so a new
recorded fact fails until the tables hold it. It also compares the RZ09-0581 row
with the constants the native Service already uses.

The tables leave out five recorded facts that only RZ09-0581 and RZ09-0528
have: the playback-mute indicator, special-key access, lamp-array access,
lighting refresh rates and the observed preset per power source. The test pins
their values.

## Differences that matter to a writer

- **Acknowledgement is per command.** On RZ09-0483, RZ09-0530 and RZ09-0484 the
  thermal setters accept a status-only reply, but 07/12 (charge limit) needs its
  exact echo. RZ09-0482 needs the echo everywhere except 07/0F.
- **"No charge limit" has three encodings.** RZ09-0581 and RZ09-0528 write and
  read `0x50` only. RZ09-0483, RZ09-0482, RZ09-0530 and RZ09-0484 write `0x50`
  and read any byte without bit 7 as no limit. The other models clear bit 7 and
  keep the stored limit.
- **Temporary full charge** is refused while any other bit of the shared 07/0F
  byte is set. RZ09-0530, RZ09-0484 and RZ09-0529 start it on external power
  only.
- **Selector 6** means Balanced on battery and Battery Balanced on external power
  on RZ09-0483 and RZ09-0482.
- **RZ09-0528** reads the High CPU with Medium GPU pair and does not write it.
- **HyperBoost SKU check** refuses a listed character only. A SKU that is missing
  or too short passes, as in Synapse.
