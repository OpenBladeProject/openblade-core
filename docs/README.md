# OpenBlade user guide

**English** · [简体中文](zh-CN/README.md) · [Русский](ru-RU/README.md)

[Fans](#fans) · [Charging](#charging) · [Lighting](#lighting) · [Game profiles](#games) · [Battery history](#history) · [Help](#help)

## First time here?

1. [Check your Blade model](../README.md#supported-laptops). You’ll need Windows 11 x64, version 24H2 or later.
2. [Download OpenBlade-Setup.exe](https://github.com/OpenBladeProject/openblade-core/releases/latest/download/OpenBlade-Setup.exe). Open it, choose **Install**, then **Launch OpenBlade**.
3. Open the [Dashboard](images/openblade-dashboard.png) to see which profile is active. Press **Ctrl+K** to find a setting. You can reopen OpenBlade from the Windows tray.

OpenBlade remembers different settings for a full-power adapter, a low-power
adapter and battery power. To keep a change, use the save button at the top of the page, such as
**Save to battery profile**. Open **Profiles** to compare saved settings.

<a id="fans"></a>

## Make the fans quieter

Open **Laptop → Fans**. The choices depend on your model, power source and performance mode.

| I want to… | Choose |
| --- | --- |
| Let the laptop manage cooling | **Automatic** |
| Keep a steady speed | **Fixed speed**, then adjust the slider |
| Change speed as the laptop warms up | **Manual fan curve**, then adjust the **CPU curve** or **GPU curve** |

Manual curves aren’t available on battery. To change how the laptop runs
when you unplug it, switch to battery power and choose a mode under
**Laptop → Performance**, such as **Battery Saver** if available.

<a id="charging"></a>

## Stop charging at 80%

Under **Laptop → Battery**, turn on **Battery protection** and set **Charge limit**
to 80% if your model offers it. To keep the new limit after a restart, use the
save button at the top of the page. The percentage is shared across power profiles.
You can switch protection on or off separately for each one.

**Need a full charge for a trip?** With protection on and the charger connected, look under
**Temporary full charge** for **Charge to 100% until unplugged**. Use that
instead of moving the slider to 100%, which turns protection off. Temporary full charge is experimental on some models.

**Want longer battery life?** Turn on **Keep apps off the NVIDIA GPU on battery** in the same place.
It is experimental. [How to allow a game](gpu-battery-block.md)
On Blade 16 (2026, RZ09-0581), you can also [turn the GPU fully off](gpu-park.md).

<a id="lighting"></a>

## Pick a keyboard color

Open **[Lighting → Keyboard](images/openblade-lighting.png)**. Adjust **Brightness**.
If your keyboard supports color, choose **Static** under **Effect** and pick a **Color**. Already have a
lighting file? Choose **Import preset** to review it before applying it.

If Windows takes over the lights, open **Windows Settings → Personalization →
Dynamic Lighting** and turn off **Use Dynamic Lighting on my devices**.

<a id="games"></a>

## Switch settings when a game starts

For example, you can enable HDR in one game without changing your desktop settings.

1. Go to **Profiles → Application profiles**. Choose **Discover installed games**
   or **Add application**. Pick the game’s `.exe`, not its launcher.
2. Name the profile. Choose **While in foreground** to switch back when you
   leave the game window, or **Until the activated process exits** to keep
   the settings until you quit.
3. Pick **Plugged in**, **Battery** or **USB-C**. Change just the settings
   you want, then choose **Save profile**. The rest come from your usual power profile.

**Prefer to change the screen yourself?** Open **Display → Built-in display**
to adjust **Refresh rate**, **Use HDR** or **Display brightness**. Manual changes take
priority over [application profiles](application-profiles.md).

<a id="history"></a>

## Check battery drain and temperatures

- **What happened overnight?** Open **Telemetry → Windows battery report**
  and choose **Load battery history**. Windows reports the last 24 hours.
- **What’s happening now?** Turn on **Enable telemetry** under **Telemetry**.
  Hover over the chart to compare power, fan speed and temperature at the same moment.

[Record a session and replay it later](telemetry-and-battery-history.md#record-and-replay)

<a id="help"></a>

## Need help?

- **A setting is missing.** Check the power source on the Dashboard and search with **Ctrl+K**. The [controls table](experimental-blade-support.md#available-controls) covers models other than the 2025 and 2026 Blade 16.
- **Controls are paused.** Export diagnostics, then choose **Resume laptop controls** in the notice. Wait for a successful check before choosing the setting again. [How recovery works](experimental-blade-support.md#if-controls-pause)
- **You use Synapse for other devices.** Check [how to run both](../README.md#using-it-with-synapse) before starting them together.
- **Your Blade isn’t listed.** Choose **Help add support**, save the identity report and attach it to a [device support request](https://github.com/OpenBladeProject/openblade-core/issues/new?template=device-support.yml).

[What’s new](../CHANGELOG.md) · [Report a problem](https://github.com/OpenBladeProject/openblade-core/issues/new/choose) · [Developer guide](developer-guide.md)
