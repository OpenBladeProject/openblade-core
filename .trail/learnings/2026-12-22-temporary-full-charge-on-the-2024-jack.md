---
title: Temporary full charge on the 2024 Blades
author: Jack
date: 2026-12-22
branch: feat/full-charge-2024-models
touches:
  - src/OpenBlade.Protocol/ExperimentalBladePort.TemporaryFullCharge.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.LocalDimming.cs
  - src/OpenBlade.Protocol/ExperimentalBladeModels.cs
  - evidence/source-reviewed-blades/2026-12-22-temporary-full-charge-rz09-0508-0509-0510.json
  - docs/experimental-blade-support.md
---

## Decided
- 0x02B6, 0x02B7 and 0x02B8 join SupportsTemporaryFullCharge, each from its own product 694, 695 and 696 files. Every product has the 07/8F decoder, whole-byte 07/0F setter, read-modify-write helper and hasBatteryChargingOverrideEnabled:!0. Pins and offsets are in the 2026-12-22 temporary-full-charge evidence JSON. Physical validation is pending.
- On 0x02B7 and 0x02B8 temporary full charge and local dimming come from the same 07/8F byte. ReadTemporaryFullChargeFlagsAsync now also records local dimming readability, so one state read does not repeat a query that just failed and a later good read lifts the skip without a Clear.
## Tried and ruled out
- Skipping the full-charge query as local dimming did after one failure: a last-seen active override would then block the charge limit until restart, because models without the Clear button have no other way to read the byte again.
## Watch out
- Synapse clears bit 04 from the host when the battery reports full. OpenBlade cancels on request or on confirmed battery power and sends nothing at 100%. Whether EC or MCU firmware clears it is not established.
- 0x06 (Maximum Fans and full charge) can only come from Synapse. Both OpenBlade controls then refuse, and leaving Custom does too, so the user has to turn one off in Synapse.
- Mini-LED 0x02B7 and 0x02B8 units default to local dimming on in Synapse, so full charge is refused until local dimming is turned off.
