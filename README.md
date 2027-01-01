<div align="center">
  <a href="https://openblade.sh/#features"><img src="docs/images/openblade-showcase.webp" width="100%" alt="Explore the OpenBlade gallery: Dashboard, Telemetry and Lighting"></a>
  <h1>Control your Razer Blade without Synapse</h1>
  <p>Set your fan speed, charging limit and keyboard lighting from the Windows tray.<br>
  OpenBlade is free and open source. No account needed.</p>
  <p><a href="https://github.com/OpenBladeProject/openblade-core/releases/latest/download/OpenBlade-Setup.exe"><img src="docs/images/download.svg" alt="Download for Windows" width="240"></a></p>
  <p><a href="#supported-laptops">Check your model</a> &nbsp; · &nbsp; <a href="docs/README.md">User guide</a> &nbsp; · &nbsp; <a href="CHANGELOG.md">What’s new</a></p>
  <p>English &nbsp; · &nbsp; <a href="README.zh-CN.md">简体中文</a> &nbsp; · &nbsp; <a href="README.ru-RU.md">Русский</a></p>
</div>

<a id="features"></a>

## How will you use your Blade?

**At your desk.** Set a charge limit for long days plugged in. For a quieter
workspace, choose a low fan speed or draw your own fan curve.

**In a game.** Give each game its own [profile](docs/application-profiles.md).
Have OpenBlade turn on HDR, change the refresh rate and switch to your favorite
[keyboard lighting](docs/images/openblade-lighting.png) when you start playing.

**On battery.** Set Battery Saver to kick in when you unplug.
Check the [dashboard](docs/images/openblade-dashboard.png) for power use
and find apps keeping the NVIDIA GPU awake.

OpenBlade remembers separate settings for full-power adapters, low-power
adapters and battery power. Profiles switch automatically even when the window is closed.

<details>
<summary><strong>Explore more controls</strong></summary>

- Choose a power mode, use automatic or fixed fan speeds and adjust NVIDIA GPU clock offsets.
  Start HyperBoost on full-power AC with or without a cooling pad.
- Check battery health, rearrange live readings and
  [chart temperatures, fan speeds and battery use](docs/telemetry-and-battery-history.md).
  Save readings to CSV or view Windows battery history.
- [Keep apps off the NVIDIA GPU on battery](docs/gpu-battery-block.md) so it can sleep, or [park the GPU](docs/gpu-park.md) on RZ09-0581. Both are experimental.
- Customize the lid logo, reactive keyboard effects and mute indicators.
  Load Razer `.chroma` files or share `.oblight` presets.
- Adjust display brightness, function keys and M1–M5 shortcuts on the Fn layer.
- Set fan speeds and temperature curves on the [Razer Laptop Cooling Pad](docs/cooling-pad.md)
  and sync its lighting with the keyboard. Pad support is experimental.

</details>

## Supported laptops

OpenBlade runs on **Windows 11 x64, version 24H2 or later**. It supports select
Blade 14, 15, 16, 17, 18, Pro 17 and Stealth 13 models. Available controls vary by model.

<details>
<summary><strong>See all 39 supported models by year</strong></summary>

| Laptop | Model number |
| --- | --- |
| Razer Blade 16 (2026) | `RZ09-0581` |
| Razer Blade 18 (2026) | `RZ09-0582` |
| Razer Blade 16 (2025) | `RZ09-0528` |
| Razer Blade 18 (2025) | `RZ09-0529` |
| Razer Blade 14 (2025) | `RZ09-0530` |
| Razer Blade 14 (2024) | `RZ09-0508` |
| Razer Blade 16 (2024) | `RZ09-0510` |
| Razer Blade 18 (2024) | `RZ09-0509` |
| Razer Blade 16 (2023) | `RZ09-0483` |
| Razer Blade 14 (2023) | `RZ09-0482` |
| Razer Blade 18 (2023) | `RZ09-0484` |
| Razer Blade 15 (2023) | `RZ09-0485` |
| Razer Blade 14 (2022) | `RZ09-0427` |
| Razer Blade 15 (2022) | `RZ09-0421` |
| Razer Blade 17 (2022) | `RZ09-0423` |
| Razer Blade 14 (2021) | `RZ09-0370` |
| Razer Blade 17 (Mid 2021) | `RZ09-0406` |
| Razer Blade 15 Advanced (Mid 2021) | `RZ09-0409` |
| Razer Blade 15 Base (Early 2021) | `RZ09-0369` |
| Razer Blade 15 Base (Mid 2021) | `RZ09-0410` |
| Razer Blade 15 Advanced (Early 2021) | `RZ09-0367` |
| Razer Blade Pro 17 (Early 2021) | `RZ09-0368` |
| Razer Blade 15 Base (Early 2020) | `RZ09-0328` |
| Razer Blade 15 Advanced (Early 2020) | `RZ09-0330` |
| Razer Blade 15 Base (Late 2020) | `RZ09-0351` |
| Razer Blade Pro 17 (Early 2020) | `RZ09-0329` |
| Razer Blade Stealth 13 (Early 2020) | `RZ09-03102` |
| Razer Blade Stealth 13 (Late 2020) | `RZ09-0327` |
| Razer Blade 15 Advanced (Mid 2019) | `RZ09-0301` |
| Razer Blade 15 Advanced (Late 2019) | `RZ09-0313` |
| Razer Blade 15 Base (2019) | `RZ09-0300` |
| Razer Blade Pro 17 (2019) | `RZ09-0287` |
| Razer Blade Pro 17 (Late 2019) | `RZ09-0314` |
| Razer Blade 15 Advanced (Early 2019) | `RZ09-0288` |
| Razer Blade 15 Studio Edition (Late 2019) | `RZ09-03135` |
| Razer Blade Stealth 13 (Early 2019) | `RZ09-0281` |
| Razer Blade Stealth 13 (Late 2019) | `RZ09-0310` |
| Razer Blade 15 Advanced (2018, black or Mercury White) | `RZ09-0238` |
| Razer Blade 15 Base (2018) | `RZ09-0270` |

See [features and testing by model](docs/experimental-blade-support.md).

</details>

**Don’t see your Blade?** Select **Help add support** in OpenBlade, save the
identity report and attach it to a [support request](https://github.com/OpenBladeProject/openblade-core/issues/new?template=device-support.yml).

<a id="install"></a>

## Get started

1. Download **OpenBlade-Setup.exe** from the [latest release](https://github.com/OpenBladeProject/openblade-core/releases/latest).
2. Double-click the file and choose **Install**. Setup asks for administrator
   permission when needed and offers to install .NET 10 Desktop Runtime if it’s missing.
3. Choose **Launch OpenBlade**. Open it again from the Windows tray.

<a id="using-it-with-synapse"></a>

<details>
<summary><strong>Can I keep Synapse for my other Razer devices?</strong></summary>

OpenBlade works on its own. To use both, check your model and follow the
[Synapse Blade Blocker](https://github.com/OpenBladeProject/synapse-blade-blocker)
instructions. OpenBlade checks the patch before [running alongside Synapse](docs/synapse-blade-blocker.md).

</details>

<details>
<summary><strong>Do I need extra drivers?</strong></summary>

Core controls work without extra drivers. On Blade 16 (2025 and 2026), the
brightness keys show the Windows flyout if the [matching Razer driver](docs/razer-brightness-driver-package.md)
is installed. Otherwise, they show OpenBlade’s flyout.

</details>

<details>
<summary><strong>Profiles, languages, updates and uninstalling</strong></summary>

Each Windows user can save, import and export their own profiles. The interface
supports English, Simplified Chinese and Russian.

Update checks are optional. Choose Stable or Nightly. Nightly test builds may
be unsigned and trigger a Windows warning.

To uninstall, go to **Windows Settings → Apps → Installed apps**. You can
keep or remove your saved profiles.

</details>

<a id="development"></a>

## Contribute

[Developer guide](docs/developer-guide.md) · [Contribution rules](AGENTS.md) · [Versioning](VERSIONING.md) · [Documentation](https://github.com/OpenBladeProject/openblade-docs) · [Brand assets](https://github.com/OpenBladeProject/openblade-branding)

<a id="license"></a>

[GNU General Public License v3 or later](LICENSE)
