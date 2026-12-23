# Fan Stop coverage across Blade models

This table covers every supported model. The first 19 were screened
for the guarded Stop/Auto feature. The later profiles below have
no reviewed exact-model EC Stop contract; their ordinary thermal source review
does not admit Stop commands. Ordinary fixed-RPM or Maximum Fans controls have
separate contracts. A positive minimum RPM does not establish whether the EC
can stop a fan.

The shared implementation requires exact host/HID and reviewed EC-version
admission, an already-installed reviewed InpOut driver, fresh temperature and
power checks, and verified Auto restoration. PawnIO supplies CPU readings only.
Entry remains USB-C Balanced. Source review and physical validation are recorded
separately; the new models do not inherit RZ09-0581's physical results.

| Model | Stop evidence | Implementation or remaining work |
|---|---|---|
| Blade 16 RZ09-0581 | [Physically validated](so6120-stop-auto-guardian.md), SO6120 EC 1.04 | Existing guarded backend. |
| Blade 16 RZ09-0528 | [Source reviewed](fan-stop-so6110-source-review.md), SO6110 EC 1.09 | Shared two-fan backend with its own identity and firmware contract. |
| Blade 16 RZ09-0483 | [Standard SO690 EC 2.01](fan-stop-so690-source-review.md) and [Lamborghini SO695 EC 1.01](fan-stop-so695-source-review.md), source reviewed | Separate firmware entries; journaled board-identifier reads distinguish standard `3006` from Lamborghini `3009`. |
| Blade 16 RZ09-0510 | [Source reviewed](fan-stop-so6100-source-review.md), SO6100 EC 1.02 | Shared two-fan backend; ordinary fixed-RPM support is not a prerequisite. |
| Blade 14 RZ09-0530 | [Source reviewed](fan-stop-pi4110-source-review.md), PI4110 EC 1.03 | Shared two-fan backend with its own exact contract. |
| Blade 15 RZ09-0421 | [Source reviewed](fan-stop-ch580-source-review.md), CH580 EC 1.03 | Shared two-fan backend with its own exact contract. |
| Blade 14 RZ09-0427 | [Source reviewed](fan-stop-pi480-source-review.md), PI480 EC 1.03 and 1.06 | Separate reviewed version entries share the two-fan backend. |
| Blade 18 RZ09-0484 | [Three-channel zero duty](fan-stop-blade18-source-findings.md), [primary-reader conditions](fan-stop-it8320-trigger-investigation.md) and [alternate-reader ownership gap](fan-stop-bram3-readback-review.md), KI890 EC 1.07 | Shared entry, journal and Auto handback run in simulation. Live guardian integration needs independent third-channel duty readback and completion ownership. |
| Blade 18 RZ09-0509 | Same source-backed control and conditional readback design, independently examined for KI8100 EC 1.02 | Same simulation coverage and remaining live transport work. |
| Blade 18 RZ09-0529 | Same source-backed control and conditional readback design, independently examined for KI8110 EC 1.06 | Same simulation coverage and remaining live transport work. |
| Blade 17 RZ09-0423 | Same source-backed control and conditional readback design, independently examined for DI780 EC 1.05 | Same simulation coverage and remaining live transport work. |
| Blade 14 RZ09-0482 | No exact Stop contract yet | [MCU fan/mode bridge traced](fan-stop-pi490-mcu-bridge-review.md): named duty command unsupported; EC-side zero duty/readback/Auto still missing. [BIOS host interfaces](fan-stop-missing-model-host-interfaces.md) add generic transport, not fan semantics. |
| Blade 14 RZ09-0508 | No exact Stop contract yet | [BIOS 1.06 inspected](fan-stop-blade14-missing-ec-evidence.md). [Host EC interfaces traced](fan-stop-missing-model-host-interfaces.md); no implemented complete fan hook or EC payload identified. |
| Blade 15 Base RZ09-0328 | No exact Stop contract yet | [Signed DA550 BIOS 1.03 and 1.06 inspected](fan-stop-reader-and-ec-followup.md#seven-models-with-missing-receiver-evidence). EC image and receiver behavior are still missing. |
| Blade 14 RZ09-0370 | No exact Stop contract yet | [BIOS 1.08 inspected](fan-stop-blade14-missing-ec-evidence.md). [EC-init modules resolve to host ACPI plumbing](fan-stop-missing-model-host-interfaces.md); no complete fan contract identified. |
| Blade 15 Advanced RZ09-0330 | [Source reviewed](fan-stop-ch551-source-review.md), CH551 EC 1.01 | Shared two-fan backend. Uses the exact existing Windows product name and reported EC version; mapped E0/E1 are not version registers on this model. |
| Blade 15 Base RZ09-0351 | No exact Stop contract yet | [Signed OL510 selectors](fan-stop-reader-and-ec-followup.md#seven-models-with-missing-receiver-evidence) establish SSID `1A58200D`. A usable EC image remains missing. |
| Blade 15 Base RZ09-0369 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-blades-issue-1023.md) only; no Stop commands admitted. |
| Blade 15 Advanced RZ09-0301 | No exact Stop contract yet | [Exact MCU bridge traced](fan-stop-reader-and-ec-followup.md#seven-models-with-missing-receiver-evidence). Receiver-side zero handling, actual duty and verified Auto remain open. |
| Blade 15 Advanced RZ09-0313 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0313.md) only; no EC image is published and no Stop commands are admitted. |
| Blade 15 Base RZ09-0300 | No exact Stop contract yet | [Signed D3 BIOS 1.03 inspected](fan-stop-blade15-missing-ec-evidence.md), including both exact Base 2019 variants. [Host EC interfaces traced](fan-stop-missing-model-host-interfaces.md); fan semantics still missing. |
| Blade 15 Advanced RZ09-0409 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-blades-issue-949.md) only; no Stop commands admitted. |
| Blade 17 RZ09-0406 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-blades-issue-1048.md) only; no Stop commands admitted. |
| Blade Pro 17 RZ09-0287 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-blades-issue-949.md) only; no Stop commands admitted. |
| Blade Pro 17 RZ09-0314 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-blades-issue-949.md) only; no Stop commands admitted. |
| Blade 18 RZ09-0582 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0582.md) only; no Stop commands admitted. |
| Blade 15 RZ09-0485 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0485.md) only; no Stop commands admitted. |
| Blade 15 Base RZ09-0410 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0410.md) only; no Stop commands admitted. |
| Blade 15 Advanced RZ09-0367 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0367.md) only; no Stop commands admitted. |
| Blade Pro 17 RZ09-0368 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0368.md) only; no Stop commands admitted. |
| Blade Pro 17 RZ09-0329 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0329.md) only; no Stop commands admitted. |
| Blade Stealth 13 RZ09-03102 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0310-0252.md) only; no Stop commands admitted. |
| Blade Stealth 13 RZ09-0327 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0327.md) only; no Stop commands admitted. |
| Blade 15 Advanced RZ09-0288 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0288.md) only; no Stop commands admitted. |
| Blade 15 Studio Edition RZ09-03135 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0313-024d.md) only; no Stop commands admitted. |
| Blade Stealth 13 RZ09-0281 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0281.md) only; no Stop commands admitted. EC 1.02 turns the fans off below the minimum in one mode only; OpenBlade does not use it. |
| Blade Stealth 13 RZ09-0310 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0310-024a.md) only; no Stop commands admitted. |
| Blade 15 Advanced RZ09-0238 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0238-0233.md) only; no Stop commands admitted. |
| Blade 15 Base RZ09-0270 | Not established; exact EC Stop contract not reviewed | [Ordinary thermal support](source-reviewed-rz09-0270.md) only; no Stop commands admitted. |

For the four models with additional channels, the [expanded scheduling model](fan-stop-it8320-trigger-investigation.md)
finds no false read success from extra notifications alone under its writer and
execution assumptions. It does find a stale callback that can erase a later
Auto request. The [interrupt store follow-up](fan-stop-reader-and-ec-followup.md#interrupt-writers-and-command-publication)
bounds computed destinations within the retained interrupt graph. It also
finds a direct lifecycle clear of actual duty 3. The exact-chip host-write
trigger and interrupt drainage still need evidence. One residual notification
is enough to erase Auto in the bounded scheduling model.
The [alternate reader](fan-stop-bram3-readback-review.md) has exact 302/303
port-base evidence on all four images, but ordinary callbacks share its address
bytes. A conditional staging race returns a wrong zero; reachability under an
independently clean FE session is not established. Observing FE alone does not
prove callback drainage. A [separate legacy completion fence and exact MCU
I²C route](fan-stop-reader-and-ec-followup.md) narrow the remaining work.
The fence orders the D0 tail under serialized callbacks. The fixed primary
map can observe the I²C bank and verify actual restore fields independently.
The bounded model catches a false success that same-bank I²C readback can
miss. Exclusive bank ownership and guardian handback remain prerequisites.
The [keyboard bus trace](fan-stop-reader-and-ec-followup.md#keyboard-bridge-scheduling-and-bus-completion)
finds shared transfer staging between the timer-driven HID bridge and the
foreground worker. A bridge reply does not establish bus idle.

For the other seven models, six have signed BIOS packages inspected through
their complete extractable payload trees; RZ09-0351 still lacks a usable BIOS
or EC carrier.
No exact EC Stop contract was established. Existing Automatic-only HID support
does not prevent an independent EC implementation, and unidentified payloads do
not establish that a model is incapable of fan stop. The linked evidence reports
pin the packages, extraction methods, remaining limits and next useful sources.
The [host-interface follow-up](fan-stop-missing-model-host-interfaces.md)
traces six BIOSes beyond payload labels. The [later package and MCU
review](fan-stop-reader-and-ec-followup.md#seven-models-with-missing-receiver-evidence)
adds two older Blade 14 BIOSes, exact Intel ME selectors and the RZ09-0301
thermal MCU path. The missing EC contracts remain receiver-side.
The [receiver acquisition follow-up](fan-stop-reader-and-ec-followup.md#receiver-acquisition-and-pi490-speed-feedback)
identifies separate flash candidates for DA530 and CH530 and traces PI490's
cached speed read. CH530 is the highest-priority receiver image.
