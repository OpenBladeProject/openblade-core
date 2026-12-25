using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Windows.Storage.Pickers;

namespace OpenBlade.Tray;

public sealed partial class MainWindow
{
    private static readonly TimeSpan DiscreteGpuBlockObservationInterval = TimeSpan.FromSeconds(5);

    private void UpdateDiscreteGpuBlockObservationState()
    {
        if (!localizationSnapshotMode
            && Volatile.Read(ref windowVisible)
            && (LaptopPage.Visibility == Visibility.Visible
                || (HomePage.Visibility == Visibility.Visible
                    && IsDashboardCardPinned(DashboardCardKind.Battery))))
        {
            discreteGpuBlockObservationLoop.StartOrWake();
        }
        else
        {
            discreteGpuBlockObservationLoop.Stop();
        }
    }

    private async void OnDiscreteGpuBlockToggled(object sender, RoutedEventArgs args)
    {
        DiscreteGpuBlockViewModel block = ViewModel.DiscreteGpuBlock;
        if (localizationSnapshotMode || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle || !block.CanEdit || toggle.IsOn == block.IsOn)
        {
            return;
        }
        await RunHandlerAsync(() => block.SetEnabledAsync(toggle.IsOn), nameof(OnDiscreteGpuBlockToggled));
        toggle.IsOn = block.IsOn;
    }

    private async void OnAddDiscreteGpuAllowedApp(object sender, RoutedEventArgs args)
    {
        if (localizationSnapshotMode || Volatile.Read(ref disposed) != 0)
        {
            return;
        }
        await RunHandlerAsync(async () =>
        {
            var picker = new FileOpenPicker(AppWindow.Id)
            {
                Title = LocalizedResources.Get("Feature_6fce74ac10dd", "Choose an executable"),
            };
            picker.FileTypeFilter.Add(".exe");
            if (await picker.PickSingleFileAsync() is { } selected)
            {
                await ViewModel.DiscreteGpuBlock.AddAppAsync(selected.Path);
            }
        }, nameof(OnAddDiscreteGpuAllowedApp));
    }

    private async void OnRemoveDiscreteGpuAllowedApp(object sender, RoutedEventArgs args)
    {
        if (localizationSnapshotMode || Volatile.Read(ref disposed) != 0
            || (sender as FrameworkElement)?.DataContext is not DiscreteGpuAllowedApp app)
        {
            return;
        }
        await RunHandlerAsync(
            () => ViewModel.DiscreteGpuBlock.RemoveAppAsync(app.Path),
            nameof(OnRemoveDiscreteGpuAllowedApp));
    }
}
