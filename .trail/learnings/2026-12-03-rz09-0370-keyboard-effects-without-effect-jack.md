---
title: RZ09-0370 keyboard effects without effect readback; no firmware Fn toggle
author: Jack
date: 2026-12-03
branch: feat/rz09-0370-keyboard-effects-fn-keys
cost: { minutes: 43, tokens: 673128 }
touches:
  - Directory.Build.props
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-lighting.md
  - docs/zh-CN/experimental-blade-support.md
  - evidence/source-reviewed-blades/2026-11-13-complete-lighting-pass.json
  - src/OpenBlade.Contracts/DeviceState.cs
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
  - src/OpenBlade.Protocol/ExperimentalBladeModels.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.Lighting.cs
---

## Decided
- RZ09-0370 (1532:0270) admits built-in keyboard effects Off, Static, Breathing (random/single/dual), Spectrum and Wave (left/right) through 03/0A. Synapse 624's encoder (rzDevice25 module 37744), OpenRazer 477f4d6d standard matrix setters and OpenRGB blade_14_2021_device agree on the arguments. Evidence: evidence/source-reviewed-blades/2026-12-03-rz09-0370-keyboard-effects.json.
- No source has an effect getter, so the effect is OpenBlade intent, as in Synapse. `DeviceCapabilities.KeyboardEffectReadbackUnavailable` (IPC protocol 91) tells the coordinator to accept setter completion without effect readback, including Off. Brightness (03/03 with 03/83) and logo keep their own readback.
- The dedicated path is `SetIntentOnlyMatrixLightingAsync`; it does not go through the shared SetLightingAsync effect/readback machinery. ReadState still returns no effect for 0270.
- Host-drawn effects and 03/0B frames stay unadmitted: there is no baseline to restore after host frames end.

## Tried and ruled out
- A firmware Fn toggle (02/06 [0, state], transaction 0xFF) for 0370. OpenRazer creates fn_toggle only for the Late 2016, QHD and Stealth blocks (razerkbd_driver.c L5860-L5889); the 0270 case is in the next block (L5891-L5929), which creates matrix effects and logo only. An earlier reading misattributed the Stealth block's fn_toggle line to 0270. Synapse 624 has no firmware Fn swap either; it remaps keys on the host through Driver mode. Admitting 02/06 would copy another model's command.
- The 03/03 brightness setter reply must echo its arguments; a test fake that returns an empty payload fails ExchangeAsync's echo check with "did not match the command contract".

## Watch out
- Before citing an OpenRazer device-file block, print the whole case list through its `break;`. Adjacent blocks in razerkbd_driver.c share most CREATE_DEVICE_FILE lines.
- Vendor files under C:\tmp\blade-review-2021-2022 are autocrlf checkouts. Strip CR before hashing to match the pinned served bytes.
- A protocol51 frozen reader rejects unmapped members, so every new DeviceCapabilities field must be hidden in the protocol51 projection.
