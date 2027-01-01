<div align="center">
  <a href="https://openblade.sh/zh-CN/#features"><img src="docs/images/openblade-showcase.webp" width="100%" alt="查看 OpenBlade 截图：仪表板、遥测和灯光"></a>
  <h1>无需 Synapse，轻松管理 Razer Blade</h1>
  <p>在 Windows 系统托盘中就能调节风扇转速、充电上限和键盘灯光。<br>
  OpenBlade 免费开源，无需注册账户。</p>
  <p><a href="https://github.com/OpenBladeProject/openblade-core/releases/latest/download/OpenBlade-Setup.exe"><img src="docs/images/download.zh-CN.svg" alt="下载 Windows 版" width="212"></a></p>
  <p><a href="#supported-laptops">查看支持的型号</a> &nbsp; · &nbsp; <a href="docs/zh-CN/README.md">使用指南</a> &nbsp; · &nbsp; <a href="CHANGELOG.md">更新内容</a></p>
  <p><a href="README.md">English</a> &nbsp; · &nbsp; 简体中文 &nbsp; · &nbsp; <a href="README.ru-RU.md">Русский</a></p>
</div>

<a id="features"></a>

## 你的 Blade，平时怎么用？

**日常办公。** 经常插着电源使用？可以设置充电上限。想让风扇安静些，可以调低转速，
也可以自定义风扇曲线，让转速随温度升高而提高。

**玩游戏。** 为每款游戏创建独立的[应用配置](docs/application-profiles.md)。
开始游戏时，自动开启 HDR、切换刷新率，换上你喜欢的[键盘灯效](docs/images/openblade-lighting.png)。

**外出使用。** 可以设置为拔掉电源后自动切换到节电模式。
在[仪表盘](docs/images/openblade-dashboard.png)上查看功耗，找出让 NVIDIA 显卡无法休眠的应用。

OpenBlade 会为全功率适配器、低功率适配器和电池供电分别保存设置。
关闭窗口后，配置仍会自动切换。

<details>
<summary><strong>查看更多功能</strong></summary>

- 选择电源模式，使用自动或固定风扇转速，调整 NVIDIA GPU 频率偏移。
  使用全功率适配器供电时，无论是否搭配散热底座，都可以开启 HyperBoost。
- 查看电池健康状况，自由排列实时读数，通过[图表](docs/telemetry-and-battery-history.md)查看温度、风扇转速和电池功耗。
  还可以将读数保存为 CSV 文件，或查看 Windows 电池使用历史。
- [使用电池时不让应用使用 NVIDIA GPU](docs/gpu-battery-block.md)，让它保持休眠；RZ09-0581 还可以[停放 GPU](docs/gpu-park.md)。两者均为实验性功能。
- 设置顶盖标志灯效、键盘响应灯效和静音指示灯。加载 Razer `.chroma` 文件或分享 `.oblight` 预设。
- 调整屏幕亮度、功能键行的行为，以及配合 Fn 使用的 M1 至 M5 快捷键。
- 设置 [Razer 散热底座](docs/cooling-pad.md)的风扇转速和温度曲线，并与键盘同步灯效。散热底座支持仍处于实验阶段。

</details>

<a id="supported-laptops"></a>

## 支持的笔记本

OpenBlade 需要 **Windows 11 x64（24H2 或更新版本）**。
支持 Blade 14、15、16、17、18、Pro 17 和 Stealth 13 系列中的部分型号。可用功能因型号而异。

<details>
<summary><strong>按年份查看全部 39 款支持的机型</strong></summary>

| 笔记本 | 型号 |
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
| Razer Blade 17（2021 年中） | `RZ09-0406` |
| Razer Blade 15 Advanced（2021 年中） | `RZ09-0409` |
| Razer Blade 15 Base（2021 年初） | `RZ09-0369` |
| Razer Blade 15 Base（2021 年中） | `RZ09-0410` |
| Razer Blade 15 Advanced（2021 年初） | `RZ09-0367` |
| Razer Blade Pro 17（2021 年初） | `RZ09-0368` |
| Razer Blade 15 Base（2020 年初） | `RZ09-0328` |
| Razer Blade 15 Advanced（2020 年初） | `RZ09-0330` |
| Razer Blade 15 Base（2020 年末） | `RZ09-0351` |
| Razer Blade Pro 17（2020 年初） | `RZ09-0329` |
| Razer Blade Stealth 13（2020 年初） | `RZ09-03102` |
| Razer Blade Stealth 13（2020 年末） | `RZ09-0327` |
| Razer Blade 15 Advanced（2019 年中） | `RZ09-0301` |
| Razer Blade 15 Advanced（2019 年末） | `RZ09-0313` |
| Razer Blade 15 Base (2019) | `RZ09-0300` |
| Razer Blade Pro 17 (2019) | `RZ09-0287` |
| Razer Blade Pro 17（2019 年末） | `RZ09-0314` |
| Razer Blade 15 Advanced（2019 年初） | `RZ09-0288` |
| Razer Blade 15 Studio Edition（2019 年末） | `RZ09-03135` |
| Razer Blade Stealth 13（2019 年初） | `RZ09-0281` |
| Razer Blade Stealth 13（2019 年末） | `RZ09-0310` |
| Razer Blade 15 Advanced（2018，黑色或水银白） | `RZ09-0238` |
| Razer Blade 15 Base (2018) | `RZ09-0270` |

查看[各型号的功能和测试详情](docs/zh-CN/experimental-blade-support.md)。

</details>

**找不到你的 Blade？** 在 OpenBlade 中选择**协助添加支持**，保存设备身份报告，
并将其附加到[支持请求](https://github.com/OpenBladeProject/openblade-core/issues/new?template=device-support.yml)中。

<a id="install"></a>

## 开始使用

1. 从[最新版本](https://github.com/OpenBladeProject/openblade-core/releases/latest)下载 **OpenBlade-Setup.exe**。
2. 双击文件，选择**安装**。安装程序会在需要时请求管理员权限。
   如果缺少 .NET 10 Desktop Runtime，安装程序会提供安装选项。
3. 选择**启动 OpenBlade**。之后可从 Windows 系统托盘再次打开。

<a id="using-it-with-synapse"></a>

<details>
<summary><strong>还能用 Synapse 管理其他 Razer 设备吗？</strong></summary>

OpenBlade 可以独立运行。如需同时使用两者，请先查看
[Synapse Blade Blocker](https://github.com/OpenBladeProject/synapse-blade-blocker)
支持的型号，并按说明安装补丁。OpenBlade 会先检查补丁，再允许[与 Synapse 同时运行](docs/zh-CN/synapse-blade-blocker.md)。

</details>

<details>
<summary><strong>需要额外安装驱动吗？</strong></summary>

核心功能无需额外驱动。在 Blade 16（2025 和 2026）上，如果已安装[对应型号的 Razer 驱动](docs/zh-CN/razer-brightness-driver-package.md)，
按亮度键时会显示 Windows 自带的亮度浮窗。否则会显示 OpenBlade 的浮窗。

</details>

<details>
<summary><strong>配置、语言、更新与卸载</strong></summary>

每位 Windows 用户都可以保存、导入和导出自己的配置。界面支持英语、简体中文和俄语。

你可以自行决定是否检查更新，并选择 Stable 或 Nightly 渠道。
Nightly 测试版本可能未签名，Windows 可能会显示警告。

如需卸载，请打开 **Windows 设置 → 应用 → 已安装的应用**。卸载时可以选择保留或删除已保存的配置。

</details>

<a id="development"></a>

## 参与项目

[开发者指南](docs/developer-guide.md) · [贡献规则](AGENTS.md) · [版本管理](VERSIONING.md) · [用户文档](https://github.com/OpenBladeProject/openblade-docs) · [品牌资源](https://github.com/OpenBladeProject/openblade-branding)

<a id="license"></a>

[GNU 通用公共许可证第 3 版或更新版本](LICENSE)
