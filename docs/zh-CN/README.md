# OpenBlade 使用指南

[English](../README.md) · **简体中文** · [Русский](../ru-RU/README.md)

[风扇](#fans) · [充电](#charging) · [灯光](#lighting) · [游戏配置](#games) · [电池记录](#history) · [常见问题](#help)

## 第一次使用？

1. [查看是否支持你的灵刃](../../README.zh-CN.md#supported-laptops)。需要 Windows 11 x64 24H2 或更高版本。
2. [下载 OpenBlade-Setup.exe](https://github.com/OpenBladeProject/openblade-core/releases/latest/download/OpenBlade-Setup.exe)。打开安装程序，选择**安装**，然后选择**启动 OpenBlade**。
3. 在[仪表板](../images/openblade-dashboard.png)查看当前配置方案。按 **Ctrl+K** 可搜索设置。以后可以从 Windows 系统托盘重新打开 OpenBlade。

使用全功率适配器、低功率适配器或电池时，OpenBlade 可以分别记住不同的设置。
要保留改动，请点击页面顶部的保存按钮，例如**保存到电池配置方案**。在**配置方案**页面可以对比已保存的设置。

<a id="fans"></a>

## 降低风扇噪声

打开**笔记本电脑 → 风扇**。可选项取决于机型、电源和性能模式。

| 目标 | 操作 |
| --- | --- |
| 让电脑自行控制散热 | 选择**自动** |
| 保持恒定转速 | 选择**固定转速**，然后拖动滑块 |
| 根据温度调整转速 | 选择**手动风扇曲线**，再调整 **CPU 曲线**或 **GPU 曲线** |

使用电池时无法使用手动风扇曲线。要设置拔掉电源后的运行模式，请先断开适配器，
再打开**笔记本电脑 → 性能**，选择可用的模式，例如**节能模式**。

<a id="charging"></a>

## 充到 80% 就停止

打开**笔记本电脑 → 电池**，开启**电池保护**。如果机型支持，请将**充电上限**设为 80%。
各个电源配置方案共用同一个百分比，但可以分别开启或关闭电池保护。

**出门前想充满电？** 保持电池保护开启并接上电源，看看**临时充满电**下是否有**充电至 100%，直至拔下电源**。
请选择此项，不要直接将滑块调到 100%，否则会关闭电池保护。部分机型的临时充满电功能仍处于实验阶段。

**想延长续航？** 在同一位置开启**使用电池时不让应用使用 NVIDIA GPU**。
此功能为实验性功能。[如何允许某个游戏使用](../gpu-battery-block.md)（英文）
在 Blade 16（2026，RZ09-0581）上，还可以[完全关闭 GPU](../gpu-park.md)（英文）。

<a id="lighting"></a>

## 更改键盘颜色

打开[灯光 → 键盘](../images/openblade-lighting.png)，调整**亮度**。如果键盘支持更改颜色，可将**效果**设为**静态**，再选择**颜色**。
已有灯光文件？选择**导入预设**，先查看效果再应用。

如果 Windows 接管了键盘灯光，请打开 **Windows 设置 → 个性化 → 动态照明**，关闭在设备上使用动态照明的选项。

<a id="games"></a>

## 启动游戏时自动切换设置

例如，你可以只在玩某款游戏时开启 HDR，不改变平时的桌面设置。

1. 打开**配置方案 → 应用配置**，选择**查找已安装的游戏**或**添加应用**。选择游戏本身的 `.exe` 文件，而不是启动器。
2. 为配置命名。选择**位于前台时**，切换到其他窗口时就会恢复原来的设置；选择**直到激活的进程退出**，则会保留游戏设置直到退出游戏。
3. 选择**交流电源**、**电池**或 **USB-C**。只修改需要的设置，然后选择**保存配置**。其余设置沿用相应的电源配置方案。

**想手动调节屏幕？** 打开**显示 → 内置显示器**，可以调整刷新率、HDR 和显示器亮度。
手动设置优先于[应用配置](../application-profiles.md)（英文）。

<a id="history"></a>

## 查看耗电和温度

- **昨晚用了多少电？** 打开**遥测 → Windows 电池报告**，选择**加载电池历史记录**。Windows 会显示过去 24 小时的记录。
- **现在的状态如何？** 在**遥测**中打开**启用遥测**，将指针移到图表上，对比同一时刻的功耗、风扇转速和温度。

[记录数据并在稍后回放](../telemetry-and-battery-history.md#record-and-replay)（英文）

<a id="help"></a>

## 常见问题

- **找不到某项设置？** 先在仪表板确认当前电源，再按 **Ctrl+K** 搜索设置。除 2025 和 2026 款 Blade 16 外，其他机型还可以查看[功能表](experimental-blade-support.md#available-controls)。
- **控制功能已暂停？** 先导出诊断信息，再选择通知中的**恢复笔记本控制**。检查通过后，重新选择所需的设置。[了解恢复流程](experimental-blade-support.md#if-controls-pause)
- **其他设备还要用 Synapse？** 同时启动两个程序前，请先阅读[如何与 Synapse 一起使用](../../README.zh-CN.md#using-it-with-synapse)。
- **没有你的机型？** 选择**协助添加支持**，保存设备身份报告，并将其附在[机型支持请求](https://github.com/OpenBladeProject/openblade-core/issues/new?template=device-support.yml)中。

[更新内容](../../CHANGELOG.md) · [反馈问题](https://github.com/OpenBladeProject/openblade-core/issues/new/choose) · [开发者指南](../developer-guide.md)（英文）
