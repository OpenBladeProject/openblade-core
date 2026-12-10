# Blade 15 Advanced Mid 2021 and Blade Pro 17 2019

The later [performance and fan review](source-reviewed-thermal-967.md) expands manual fan admission and adds exact presets. Fan exclusions below describe the original admission.

The later [lighting review](source-reviewed-lighting.md) adds bounded lighting controls to these profiles. Lighting exclusions below describe the original admission.

Issue [#949](https://github.com/OpenBladeProject/openblade-core/issues/949) requests
RZ09-0409. This review also adds both 2019 Blade Pro 17 variants, RZ09-0287 and
RZ09-0314. All three are officially supported on reviewed sources; physical validation is pending.
The [admission manifest](../evidence/source-reviewed-blades/2026-11-12-issue-949-models.json)
records complete source hashes, UTF-8 byte-offset excerpts and identity pins.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0409, Blade 15 Advanced (Mid 2021) | `Blade 15 Advanced Model (Mid 2021) - RZ09-0409` | `1532:0276` | 630 | CPU 0–3 including Boost; GPU 0–2 |
| RZ09-0287, Blade Pro 17 (2019) | `Blade Pro 17 (2019)` | `1532:0234` | 564 | CPU/GPU 0–2 |
| RZ09-0314, Blade Pro 17 (Late 2019) | `Blade Pro 17 (Fall 2019)` | `1532:024C` | 588 | CPU/GPU 0–2 |

## Evidence and command boundaries

The issue's identity report and Observer inventory establish the RZ09-0409
system name. The Observer export has no control operations: its native observer
was unavailable. It cannot prove a setting change or restoration. RZ09-0287's
exact system name comes from an immutable primary DMI report, paired with the
model-specific Razer guide and USB identity. SKU and BIOS are provenance.

Each model's pinned Synapse module exposes Balanced (raw 0) and Custom (raw 4).
The RZ09-0409 UI explicitly enables CPU Boost (raw 3); RZ09-0287 and RZ09-0314 use the ordinary
0–2 selector. All three use thermal query/write profile 1, CPU zone 1 and GPU zone 2,
interface 2, report ID 0, a 90-byte protocol body within a 91-byte native feature
report, and transaction IDs 1–31. The typed commands are `0D/82`, `0D/02`,
`0D/87` and `0D/07`; fresh `07/8C` reads establish adapter wattage.

Preset and level changes require full-power AC. Automatic fan handback retains
the confirmed current preset and levels, including battery Balanced raw 0, and
uses independent readback. It does not write manual targets. A manual baseline
requires explicit Automatic handback before performance changes because target
restoration is not yet admitted. Failed or ambiguous submission pauses writes;
recovery reads current state without replay.

Fixed fans, curves, lighting, charge limits, Maximum Fans, HyperBoost and native
GPU overclocking remain unavailable. Shared source methods do not establish
those features. The [companion catalog review](https://github.com/OpenBladeProject/blade-driver-catalog/pull/30)
checks every existing driver-catalog artifact with a separate
NotEstablished decision for each model; keyboard-driver and audio integration
are not admitted. Software tests cover failure and recovery, while physical
setting changes, restoration and lifecycle behavior remain untested.

## RZ09-0409 BIOS package review for issue #1032

The [Razer BIOS 2.02 updater](https://mysupport.razer.com/app/answers/detail/a_id/5589)
is a 9,997,056-byte NSIS carrier named `RazerUpdater_v1.1.1.3_CH570-BIOSv0202.exe`.
Windows validated its Razer USA Ltd. Authenticode signature. We used
[7-Zip 26.06](https://github.com/ip7z/7zip/releases/tag/26.06) to list and extract
the selected members and [UEFIExtract A76](https://github.com/LongSoft/UEFITool/releases/tag/A76)
to generate a structural report for the BIOS image. Both tools ran offline
against the downloaded bytes. The updater and its payloads were treated as data.

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| Razer BIOS carrier | 9,997,056 | `79D1AC3BA8E74F84C5E9AF9CA47865A9BB8B5743C0EE8BE90E5CB33FC7803B09` |
| `CH570_0202.bin` | 33,554,432 | `2F6053079DD2FAA25AA1354176523215194EDDA1E173BD2B224CCB0BFBCFE510` |
| `CH570_0202_FWU.bin` | 3,736,960 | `360CE5C334462FBEF17556A43E4E5250999F6CA88C72ED76C3B97243DB5BC3EC` |

`torden.ini` lists RZ09-0409 with subsystem IDs `1A582017`, `1A582018`, and
`1A58201A`. All three leave `ECVER` and `ECExec` blank. The selected
`FlashAFUWin.bat` identifies `CH570_0202.bin` as the host BIOS payload and
`CH570_0202_FWU.bin` as the Intel Management Engine update. The BIOS report
identifies Intel descriptor, ME, and BIOS regions. Its `HidKeyboardDxe` entry
is a host UEFI driver. The archive inventory and parsed regions yielded no
separately attributable keyboard MCU or embedded-controller image. The
structural report cannot rule out unidentified embedded content.

The [pinned Synapse product 630 manifest review](https://github.com/OpenBladeProject/blade-driver-catalog/blob/7898de4c8e77aeb6481af67505e0b291d4120ae4/evidence/source-reviews/rz09-0409.json#L9-L25)
lists the Windows driver `NormalDriver_PID0276Drv` and `BladeDLL` as the
declared resources. The signed driver archive contains Windows installation
files and no separately attributable keyboard firmware member. The inspected
`BladeNative` export table has no keyboard-effect API.

### Exact Synapse keyboard lighting

Razer's [lighting-engine manifest for product 630](https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_630_0.json)
selects interface 2 and `rzDevice25LedMatrixSkipSetEffect` for the wired
device. The manifest SHA-256 is
`BF643510DFD4EDAAAC505FDEB63A3588122F644045DA17D64F4DFE73D48CD808`.
The pinned middleware selects the legacy `03/0A` effect setter and
`03/0B` RGB row writer.

| Synapse product 630 resource | SHA-256 |
| --- | --- |
| [Product effect options](https://apps.razer.com/synapse/products/630/mw/main.6098ef0f83a9cd1c24a9.js) | `57D83A4D3928BE973205AF873268D65662A1833452165EA8199F816D27BAB51B` |
| [Wired middleware dispatcher](https://apps.razer.com/synapse/products/630/mw/rzDevice25.7fc62fb8a269279f7b9e.js) | `940EE59B6B034BEE82B77779323617F817D8D400F7BF526058BFD10CDC1568BA` |
| [Wired matrix effect encoder](https://apps.razer.com/synapse/products/630/mw/rzDevice25LedMatrix.0bdbcce58345eb489009.js) | `CAFDC975CC5A5E1B69EE0145B84B91B52EF6AFDABE19BF2B481067A58A3B8279` |

An [exact-device Synapse capture](https://github.com/openrazer/openrazer/issues/1574#issuecomment-939770310)
contains eleven sequences of rows 0 through 5 followed by Custom activation.
The device descriptor identifies `1532:0276`. The capture records outgoing
reports for those operations. It contains no effect readback or restoration
round trip. The PCAP SHA-256 is
`6A9E3DACE703FCD75C2FB2B24CDE4813A8E79AC5050784FA956A1475C550C04F`.

The [shared Synapse library](https://apps.razer.com/synapse/products/630/mw/rzDevice25.7fc62fb8a269279f7b9e.js)
defines a `0F/82` Chroma getter. The [middleware caller](https://apps.razer.com/synapse/products/630/mw/6737.71d0d0b36aad77ffb446.js)
uses it on its Bluetooth branch. Its wired branch uses cached profile
settings. The reviewed RZ09-0421 CH580 image makes `0F/82` a candidate to
investigate, but the shared library and CH580 use different request
lengths. On exact `0276`, OpenBlade offers Off, Static, Breathing, Spectrum
and Wave using the pinned Synapse 630 encoder, through the same intent-only
path as RZ09-0370. The active effect stays OpenBlade intent, as in Synapse;
brightness and logo keep their own readback. A profile with an effect applies
it again on full power, profile and resume transitions.
Host-rendered effects still need exact-model ownership and restoration evidence.

### Fixed-speed fan report

Exports from [#1032](https://github.com/OpenBladeProject/openblade-core/issues/1032),
including one taken right after the failure on 0.83.0-nightly.121, show every
Fixed speed request stopping before submission because the stored `0D/81`
targets could not form a restorable baseline. That check rejected at least one
target outside the reviewed 3400–5200 RPM range, or a reply whose class or
zone byte did not match the request; the exports did not keep the `0D/81`
bytes, so they do not say which. The current-preset `0D/83` metadata (3400,
4100 and 5200 RPM) and the `0D/82` selectors were valid. Exports now keep the
`0D/81` replies and report a mismatched reply separately.

When the stored targets are outside the range, entry from Automatic now writes
and confirms the requested targets before setting the manual flags; see
[manual entry from Automatic](source-reviewed-thermal-967.md#manual-entry-from-automatic).
A mismatched reply still stops entry before any write. Physical validation on
RZ09-0409 is pending.

## Late-2019 identity evidence

The [owner's primary system report](https://forum.manjaro.org/t/login-screen-not-showing-up-50-of-time-nvidia/83863)
pairs exact SMBIOS product `Blade Pro 17 (Fall 2019)` with USB `1532:024C` in the
same report. Product 588's own Razer guide identifies RZ09-0314, and its own
pinned middleware and UI establish the bounded controls. This closes the
identity gap recorded in the earlier 2019/2020 review.

The 2019 Synapse modules contain stale early/late support links. Those links
were not used as identity evidence, and neither model inherits the other's
commands or physical results. Each Windows registry identity source must still
match the exact product name before any runtime write.
