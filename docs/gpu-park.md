# Park the NVIDIA GPU

Parking turns the NVIDIA GPU fully off by replacing its driver. Until you bring the GPU
back or restart Windows, no app can wake it. It is experimental and works on Blade 16
(2026, RZ09-0581).

Most people should keep the default, [Block apps](gpu-battery-block.md). It needs no
driver change, and lets you choose games that may still use the GPU.

| | Block apps | Park the GPU |
| --- | --- | --- |
| Works by itself on battery | Yes | No. You park and bring back the GPU yourself. |
| Games on battery | The ones you allow | None until you bring the GPU back |
| Changes the NVIDIA driver | No | Yes, until you bring it back or restart |
| Needs administrator permission | No | Yes, each time |
| Laptops | Any supported laptop with one NVIDIA GPU | RZ09-0581 |

## Use it

1. Open **Laptop → Battery → Keep apps off the NVIDIA GPU on battery** and choose
   **Park the GPU**.
2. Save your work, close other apps, and unplug the charger. The battery needs at least 40%.
3. Choose **Try it**. OpenBlade measures battery use with and without parking for about
   6 minutes, then the GPU comes back. Leave the laptop alone during that time.
4. If the trial shows a saving, choose **Park now** whenever you want to park the GPU.
5. Choose **Bring the GPU back** when you need it again. A restart also brings it back.

You need a new trial after a BIOS update or a GPU change.

## Before you start

- **A driver change can freeze Windows.** If that happens, hold the power button until the
  laptop turns off. The NVIDIA GPU comes back when you start it again.
- **Windows trusts a certificate during the driver change.** OpenBlade makes it on your PC to
  sign the driver and deletes its private key at once. It removes the certificate as soon as
  the driver is installed. No other PC has the same one.
- Parking does not work while Smart App Control is on. OpenBlade does not change that setting.
- Disconnect displays that use the NVIDIA GPU first.
- If you also have GPU Valet or BladeEco, park the GPU with only one of them at a time.
  OpenBlade does not start while one of them is changing the driver. If OpenBlade asks for a
  restart, restart before you use the other app.
- Removing OpenBlade brings the GPU back first. If Windows needs a restart for that, setup
  asks you to restart and remove OpenBlade again.

## If the GPU does not come back

1. Choose **Restart** in Windows, not **Shut down**. A task called **OpenBlade GPU Park Restore** puts the NVIDIA driver back
   at startup, even if you don't open OpenBlade. It can take a few minutes.
2. If the Battery card still says the GPU is not back, choose **Bring the GPU back**.
3. If that does not help, install the NVIDIA driver again and
   [export diagnostics](README.md). Add the parking log to your report. To copy it to your
   desktop, open Terminal as administrator and run:

   ```powershell
   Copy-Item "$env:ProgramData\OpenBlade\GpuPark\park.log" ([Environment]::GetFolderPath('Desktop'))
   ```

## How it works

On RZ09-0581, the firmware gives the GPU's PCIe slot (`\_SB.PC00.RP11`) a power resource,
`PXP`, in both `_PR0` and `_PR3`, and `_S0W` allows D3cold. Windows can therefore cut the
slot's power itself once every device on the card is idle. The reviewed tables are those of
BIOS 4.01; BIOS 4.00 has the same ones. OpenBlade sends no laptop command for this.

Two programs share the work:

- **The driver** (`native/gpu-park-driver`) is a small user-mode driver. It replaces the
  driver of the GPU and of the card's audio device, touches no hardware, and lets them idle.
- **`OpenBlade.GpuPark.exe`** is the only program that changes drivers. It records the
  original driver and sets up the restore task before the first change, and removes the
  record only after the original driver is confirmed.

If Windows does not finish a driver change, the helper makes no other one until a restart.
Only administrators can write to its records. If someone else could, it repairs that, ignores
the records, and still brings the GPU back.
OpenBlade's service releases the NVIDIA driver files while the helper works. Fan control
treats a parked GPU as asleep.

GitHub builds the driver from the source in this repository, and `provenance.json` ties the
package to that source. It is stored unsigned; each PC signs its own copy.

Parking and its driver come from BladeEco and its successor,
[GPU Valet](https://github.com/tech-braxton/gpu-valet), by tech-braxton and contributors,
used under the [MIT License](../native/gpu-park-driver/LICENSE.txt).

## Validation status

BladeEco's version of parking ran on a Blade 16 (2026) (RZ09-0581, GeForce RTX 5090) on
battery on 31 December 2026. The trial passed, and parking and bringing the GPU back worked:

- Six of six test programs could not get the NVIDIA GPU. With the block, one of the six could.
- With a program asking for the GPU every 45 seconds, parking used about 5.6 W less than
  normal and the block about 4.8 W less. That difference is within the measurement error.
- With nothing asking for the GPU, neither method saved measurable power.

GPU Valet's author reports that its whole laptop checklist passed before version 0.1.0 on a
Blade 16 (2026) with a GeForce RTX 5080, and part of it again for later versions. The list
covers sleep, hibernation, restarts, a forced power-off and an NVIDIA update while parked. OpenBlade's driver works the same way, but its helper is different: it
brings the GPU back at every restart.

OpenBlade's own version has not run on a laptop yet. Automated tests cover its sequence and
recovery. On a throw-away GitHub machine, another test installs the driver on dummy devices
and removes it. That cannot show that a real GPU loses power.

These checks remain on a laptop:

- a trial, parking, and bringing the GPU back with OpenBlade;
- the same with a custom fan curve active, which reads the NVIDIA GPU's temperature;
- a restart, sleep and resume, hibernation, and a full shutdown while the GPU is parked;
- an NVIDIA driver update while the GPU is parked;
- removing OpenBlade while the GPU is parked.
