# Blade 17 Mid 2021

Issue [#1048](https://github.com/OpenBladeProject/openblade-core/issues/1048)
requests the Blade 17 (Mid 2021), RZ09-0406. It is officially supported on
reviewed sources; physical validation is pending. The
[admission manifest](../evidence/source-reviewed-blades/2026-12-05-rz09-0406.json)
records complete source hashes, UTF-16 and UTF-8 offset excerpts and identity pins.

| Model | Exact system product | USB | Synapse | Presets |
| --- | --- | --- | --- | --- |
| RZ09-0406, Blade 17 (Mid 2021) | `Blade 17 (Mid 2021) - RZ09-0406` | `1532:0279` | 633 | Balanced raw 0, Custom raw 4 |

## Identity

Three linuxhw DMI reports, pinned to one repository commit, give the exact
system product `Blade 17 (Mid 2021) - RZ09-0406`. One of them has the same SKU
as the issue report, RZ09-0406AGA3. Synapse product 633 declares the
`PID0279Drv` driver package, and Synapse product IDs equal the decimal USB PID
(0x0279 is 633). A pinned OpenRazer header names `0x0279` as the Blade 17 Pro
(Mid 2021); the exact Windows product name drops "Pro", so the header only
corroborates the PID. SKU and BIOS are diagnostic only.

## Controls and command boundaries

Product 633 (`Dana17-7`) is a separate build of the same code as product 630
(RZ09-0409). After replacing Sentry IDs, release IDs, the webpack chunk
namespace and chunk hashes, its `rzDevice25`, `6737`, `rzDevice25LedMatrix`,
`rzDevice25LedMatrixBlade` and Wattage modules match the pinned 630 files
exactly. The middleware `main` and the UI bundle are separate builds and are
reviewed through their own excerpts.

The exact middleware lists Balanced, shown on battery, and Custom, both with a
2300–4300 RPM fan range and a 2900 RPM default. The UI bundle repeats the same
bounds and enables the CPU Boost selector, as on RZ09-0409. Custom defaults to
CPU and GPU level 1.

The commands, profile, transport and recovery match the reviewed RZ09-0409
path: thermal profile 1, interface 2, report ID 0, a 90-byte body in a 91-byte
feature report, and OpenBlade's shared transaction IDs 1–31. Custom allows CPU
levels 0–3 including Boost and GPU levels 0–2. Fixed fans and curves are
available in Balanced, intersecting the 2300–4300 RPM envelope with fresh
`0D/83` metadata. As on RZ09-0409, Custom keeps Automatic fans. Ordinary
controls also run on unclassified external power, as on the other Mid 2021
model.

Lighting is independent keyboard brightness plus logo Off, Static and
Breathing, from the exact `LOGO_EFFECTS` list and the shared LED getters and
setters. Quick effects are Synapse software effects and are not admitted.

Charge limits, temporary full charge, Maximum Fans, keyboard effects and frames,
HyperBoost, GPU mode switching, native GPU overclocking and Fan Stop are
unavailable. The
[companion catalog review](https://github.com/OpenBladeProject/blade-driver-catalog/pull/32)
records a NotEstablished decision for every existing artifact;
keyboard-driver, THX and other driver integrations are not admitted.
Software tests cover failure and recovery. Physical setting changes,
restoration and lifecycle behavior remain untested.
