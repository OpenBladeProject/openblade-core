# Blade 15 Base Early 2021

Issue [#1023](https://github.com/OpenBladeProject/openblade-core/issues/1023)
requests the Blade 15 Base Model (Early 2021), RZ09-0369. It is officially
supported on reviewed sources; physical validation is pending. The
[admission manifest](../evidence/source-reviewed-blades/2026-11-29-rz09-0369.json)
records complete source hashes, UTF-16 and UTF-8 offset excerpts and identity pins.

| Model | Exact system product | USB | Synapse | Presets |
| --- | --- | --- | --- | --- |
| RZ09-0369, Blade 15 Base (Early 2021) | `Blade 15 Base Model (Early 2021) - RZ09-0369` | `1532:026F` | 623 | Balanced raw 0, Gaming raw 1, Creator raw 2 |

## Identity

Four primary linuxhw DMI reports, pinned to one repository commit, give the
exact system product `Blade 15 Base Model (Early 2021) - RZ09-0369`. Synapse
product 623 declares the `PID026fDrv` driver package, and Synapse product IDs
equal the decimal USB PID (0x026F is 623). A pinned OpenRazer header names
`0x026F` as the Blade 15 Base Early 2021. SKU and BIOS are diagnostic only.

## Controls and command boundaries

Product 623 (`Dana6`) is a separate build of the same code as product 582
(RZ09-0300). After replacing Sentry IDs, release IDs, the webpack chunk
namespace and source-map names, its `rzDevice25`, `rzDevice25LedMatrix` and
Wattage modules match the pinned 582 files. The two `rzDevice25LedMatrixBlade`
modules also match once minified local names of three characters or fewer are
replaced, because the build swaps some of them. The middleware `main`, `6737` and UI bundles are
separate builds and are reviewed through their own excerpts.

The exact middleware lists Balanced, Creator and Gaming, each with a
4200–5400 RPM fan range. There is no Custom, Silent or Turbo list; the UI's
not-enough-battery list names Custom, but the middleware defines no Custom
levels, so Custom is not admitted. Balanced is the only preset shown on battery.

The commands, profile, transport and recovery match the reviewed RZ09-0300 and
RZ09-0351 path: thermal profile 1, interface 2, report ID 0, a 90-byte body in a
91-byte feature report, and OpenBlade's shared transaction IDs 1–31. (The
Synapse encoder itself starts at 0 and cycles 0–30.) Fixed fans and curves
intersect the 4200–5400 RPM envelope with fresh `0D/83` metadata for the current
preset. Ordinary controls also run on unclassified external power, as for the
other Base models. Lighting is independent keyboard brightness (`03/83` and
`03/03`); `LOGO_EFFECTS` is empty, so there is no logo control.

Synapse's Gaming mode passes the `0D/83` GPU and VRAM fields to native
`SetGPUValue` through the Wattage module. OpenBlade reports it in diagnostics as
observed only and does not reproduce it.

Charge limits, temporary full charge, Maximum Fans, keyboard effects and frames,
HyperBoost, native GPU overclocking and Fan Stop are unavailable. The
[companion catalog review](https://github.com/OpenBladeProject/blade-driver-catalog/pull/31)
records a NotEstablished decision for every existing artifact;
keyboard-driver, THX and other driver integrations are not admitted.
Software tests cover failure and recovery. Physical setting changes,
restoration and lifecycle behavior remain untested.
