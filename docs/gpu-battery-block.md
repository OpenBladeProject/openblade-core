# Keep apps off the NVIDIA GPU on battery

On battery, some apps wake the NVIDIA GPU even when the built-in graphics would do.
**Laptop → Battery → Keep apps off the NVIDIA GPU on battery** stops new apps from
using it, so it can stay asleep and use less power.

The setting is off by default and experimental. It works on any laptop with a single
NVIDIA GPU, and applies to everyone who uses the laptop.

## Use it

1. Turn on **Keep apps off the NVIDIA GPU on battery**.
2. Unplug the charger. OpenBlade waits until the GPU has been asleep for five seconds.
   If it stays awake, use **Close GPU apps** on the Laptop page.
3. To use the GPU for a game or another program on battery, open the row and choose
   **Add app**. While one of the allowed apps is open, all apps can use the GPU.

Plugging in the charger lifts the block. The row shows what is happening now:

| Status | Meaning |
| --- | --- |
| Plugged in | Apps can use the NVIDIA GPU. |
| Not active yet | The GPU is awake, went to sleep moments ago, or a display was just connected. |
| The NVIDIA GPU is asleep | Apps you open use the built-in graphics. |
| Paused while an app is open | An allowed app is running. |

## Good to know

- Apps that already use the GPU keep using it. The block starts once they let it sleep.
- An app that opened during the block may need a restart to use the NVIDIA GPU later.
- An allowed app can still start on the built-in graphics if it picks its graphics
  within the first tenth of a second. Close it and open it again.
- Programs that list graphics cards or read GPU sensors can still wake the GPU briefly.
  The block stays on unless the GPU is awake for 20 seconds.
- OpenBlade lifts the block as soon as you connect a display. If the display stays
  blank, turn the setting off and reconnect it.
- Leave the setting off if your laptop is set to use only the NVIDIA GPU. That GPU then
  runs the screen too.

## How it works

An app has to load NVIDIA's user-mode driver files before it can open the GPU. While
the GPU sleeps on battery, the OpenBlade service opens those files for itself. Windows
then refuses them to other programs, reports the GPU as unsupported to a new app, and
the app uses the built-in graphics.

- The GPU is not disabled, and no driver file, registry value or NVIDIA setting changes.
- Windows closes the files, and so lifts the block, if the service stops for any reason.
- The files come from the display adapter's own registration (Direct3D, Vulkan, OpenGL
  and OpenCL), plus `nvcuda.dll`. Only files inside the Windows system folders are used.
- A driver installer can still rename or delete the files.
- After opening each file, the service checks that a second open is refused. The row
  reports a block only when every file is held.
- The service reads the GPU power state from Windows, which does not wake the GPU. It
  sends no laptop command.
- Settings are saved in `gpu-block.json` in the OpenBlade machine data folder. An
  unreadable file leaves the block off.

The idea of holding the driver files comes from
[GpuSnooze](https://github.com/jallkay/GpuSnooze). OpenBlade's implementation is its own.

## Validation status

Automated tests cover the timing, release and recovery rules, and holding ordinary
files. The block itself has not been tested on a laptop yet. These checks remain:

- new Direct3D, Vulkan, OpenGL and CUDA apps use the built-in graphics during a block;
- power use on battery with and without the block;
- an external display connected to an NVIDIA-wired port during a block;
- waking the screen in an NVIDIA-only GPU mode;
- sleep and resume, and an NVIDIA driver update, during a block.
