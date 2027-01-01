#if OPENBLADE_DEVELOPER_HARNESS
using Microsoft.UI.Xaml.Controls;
using OpenBlade.Contracts;

namespace OpenBlade.Tray;

public sealed partial class MainWindow
{
    internal void ShowDiscreteGpuBlockSnapshot(Expander row)
    {
        if (!localizationSnapshotMode)
        {
            throw new InvalidOperationException("GPU block previews require disconnected snapshot mode.");
        }
        string[] apps = [@"C:\Games\Example Game\Binaries\Win64\ExampleGame.exe", @"C:\Program Files\Example\Editor.exe"];
        ViewModel.DiscreteGpuBlock.ApplyStatus(new DiscreteGpuBlockStatus(
            new DiscreteGpuBlockSettings { Enabled = true, AllowedApps = apps },
            DiscreteGpuBlockState.Blocking));
        row.IsExpanded = true;
        BringLocalizationSnapshotSectionIntoView(BatteryCard);
    }
}
#endif
