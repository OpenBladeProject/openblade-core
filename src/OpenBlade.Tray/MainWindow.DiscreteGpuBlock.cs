using System.Runtime.InteropServices;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Win32.SafeHandles;
using Microsoft.Windows.Storage.Pickers;
using OpenBlade.Contracts;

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
                await ViewModel.DiscreteGpuBlock.AddAppAsync(ResolveRunningPath(selected.Path));
            }
        }, nameof(OnAddDiscreteGpuAllowedApp));
    }

    /// <summary>
    /// Windows reports a running app by its real location, so a path through a folder link or a
    /// substituted drive would never match.
    /// </summary>
    private static string ResolveRunningPath(string path)
    {
        try
        {
            using SafeFileHandle file = File.OpenHandle(path, FileMode.Open, FileAccess.Read,
                FileShare.ReadWrite | FileShare.Delete);
            char[] buffer = new char[DiscreteGpuBlockSettings.MaximumAllowedAppPathLength + 8];
            uint length = GetFinalPathNameByHandle(file, buffer, (uint)buffer.Length, 0);
            if (length == 0 || length >= buffer.Length) { return path; }
            string resolved = new(buffer, 0, (int)length);
            // Network locations keep the form the user chose.
            return resolved.StartsWith(@"\\?\UNC\", StringComparison.Ordinal) ? path
                : resolved.StartsWith(@"\\?\", StringComparison.Ordinal) ? resolved[4..] : path;
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            return path;
        }
    }

    [DllImport("kernel32.dll", EntryPoint = "GetFinalPathNameByHandleW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern uint GetFinalPathNameByHandle(
        SafeFileHandle file, [Out] char[] path, uint length, uint flags);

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
