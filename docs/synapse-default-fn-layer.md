# Synapse default Fn layer

Static review on 2026-12-13, extended on 2026-12-22 for fifteen more laptops, established the default Fn (Hypershift) layer for
every admitted Blade from each model's own Synapse product. The pinned files,
hashes, offsets and per-product mapping lists are in
[`evidence/source-reviewed-blades/2026-12-13-synapse-default-fn-layer.json`](../evidence/source-reviewed-blades/2026-12-13-synapse-default-fn-layer.json).
All sources were read as data. No recording, capture, hardware write or
physical validation was used. Tracking: issue #593.

## What every product shares

Each of the 40 admitted products:

- maps report `4` to `razerKeyReportID` and report `5` to
  `hardwareEventReportID`, declares category `SYSTEM`, and supplies no
  `bluetoothLE` or `keyIdToKeyInput` override;
- builds its defaults through the shared runtime's
  `setDefaultMappings(..., DeviceInfo.category)`, whose Fn factory selects
  Razer key IDs **`0x0A` and `0x0B`** for `SYSTEM` devices
  (`{KEYBOARD:[1],SYSTEM:[10,11]}`);
- defines the same F-row and arrow defaults: mute, volume down/up, projection,
  previous/play/next, display brightness down/up, keyboard brightness down/up,
  Print Screen, and Page Up, Home, Page Down, End.

The pinned native mapping engine (see
[Blade 18 Fn decoder](blade18-fn-decoder.md#native-decoder)) skips the report-ID
byte and treats every remaining nonzero byte as a held key ID, in any slot and
for any report length. Report 4 is therefore an unordered snapshot: Fn is held
while the set contains `0x0A` or `0x0B`.

## Per-product shortcuts

| Products | Models | Fn+P / R / T | Fn+Delete → Insert | Not implemented |
| --- | --- | --- | --- | --- |
| 564, 571, 581, 582, 587–589, 595, 597, 598, 616, 622, 623, 633, 634 | RZ09-0287, -0270, -0301, -0300, -0313, -0314, -03135, -0330, -0328, -0329, -0351, -0368, -0369, -0406, -0410 | No | No | — |
| 563, 569, 570, 576, 586, 594, 601, 621, 624, 630 | RZ09-0238 (both), -0281, -0288, -0310, -03102, -0327, -0367, -0370, -0409 | No | Yes | — |
| 650–652, 669–672 | RZ09-0421, -0423, -0427, -0482, -0485, -0483, -0484 | Yes | Yes | — |
| 694–696 | RZ09-0508, -0510, -0509 | Yes | Yes | Fn+B |
| 709 | RZ09-0530 | Yes | Yes | Fn+B, Fn+Left Shift, Fn+Copilot, Fn+Page Up/Down |
| 711 | RZ09-0529 | Yes | No | Fn+B, Fn+V, Fn+Copilot, Fn+Page Up/Down |
| 737 | RZ09-0582 | Yes | No | Fn+B, Fn+Copilot, Fn+Page Up/Down |
| 710, 736 | RZ09-0528, RZ09-0581 | Yes | No | Fn+B, Fn+Left Shift, Fn+Copilot, Fn+Page Up/Down |

Fn+P selects the next performance mode, Fn+R the next fixed refresh rate, and
Fn+T toggles the touchpad. On products 709, 711 and 737, Synapse also maps
Fn+Copilot to the Menu key and disables Fn+Page Up and Fn+Page Down. Keys a
product does not assign, and the assignments OpenBlade does not implement,
pass through unchanged. Under architecture
rule 9 the unimplemented toggles stay recorded here and in the evidence file.

Products 710 (RZ09-0528) and 736 (RZ09-0581) define the same report and
factory, and the arrows, Fn+P, Fn+R and Fn+T, without Fn+Delete. Keyboard Driver
mode owns their function row, so their profiles leave Fn+F1–F12 to the
function-row backend, and the layer acts only while Driver mode is confirmed.
Their report 4 also still feeds their own M-key, Gaming Mode, microphone and
performance-button decoders. On the RZ09-0581 the report arrives on the
16-byte Generic Desktop collection `MI_01&COL04`, its only report-4 collection.

Products 563 and 576 share the number RZ09-0238. The Session Agent picks a profile
from the model number in service status, so neither is chosen and the layer stays off
on these two laptops until status also carries the USB product.

## Runtime

`SynapseDefaultFnLayerCatalog` binds each profile to its exact model number,
Razer USB product ID and Synapse product. The Session Agent admits the layer
only for the verified model's profile, and only for Raw Input devices whose
path names exactly that product ID. RZ09-0484 keeps its established 16-byte
report length; other profiles accept report-4 snapshots of 2 to 64 bytes.
The first collection that reports them is bound for the input lifecycle, and
a second collection makes Fn unknown until reset.

Everything else follows the existing Blade 18 path described in
[Runtime admission and verification](blade18-fn-decoder.md#runtime-admission-and-verification):
local session, exclusive built-in keyboard checked before each suppressed
edge, hook-confirmed actions (a blocked edge never reaches Raw Input),
cancellation on loss of admission, and the existing typed executors. The Fn
action executor rechecks that the verified model's profile assigns the action.

### Built-in platform devices

Windows lists some platform hardware as keyboards, such as the Intel HID event
filter (`INTC816` on the RZ09-0581) and the Windows button converter it feeds
(`ConvertedDevice`). They report system buttons, not typed keys. A
keyboard-type Raw Input device does not count as another keyboard when it is a
HID collection whose first transport ancestor, skipping HID and
`ButtonConverter` nodes, is an ACPI device. USB, Bluetooth, PS/2,
root-enumerated and software keyboards still count, and an unreadable ancestry
counts as unknown, which pauses suppression.

### Another keyboard present

With another keyboard present, the hook cannot tell which keyboard pressed a
key, so the layer lets every key through. Fn+P, Fn+R and Fn+T still act once
per new press when the Raw Input packet comes from the verified laptop keyboard
while its Fn snapshot is held, so the letter is typed as well. F-row, arrow and
Delete shortcuts pass through without an action, so they never produce both the
key and its shortcut. The diagnostic stage is `PassThroughRawInputConfirmed`.

## Remaining tests

Physical validation is pending on every model. It must establish that report 4
arrives through the registered Generic Desktop or Consumer collections without
Synapse, that Fn reports precede ordinary key events, and that firmware does
not perform the same F-row action itself. If report 4 never arrives, Fn stays
unknown and keys pass through. On the RZ09-0581 and RZ09-0528 it must also
establish that Fn+P is no longer typed, and that firmware does not already
translate Fn+arrows in Driver mode.
