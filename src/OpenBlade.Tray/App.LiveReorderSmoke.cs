#if OPENBLADE_DEVELOPER_HARNESS
using Microsoft.UI.Xaml;
using OpenBlade.Platform;

namespace OpenBlade.Tray;

public partial class App
{
    private static async Task RunLiveReorderSmokeAsync(string reportPath)
    {
        var elapsed = System.Diagnostics.Stopwatch.StartNew();
        void Phase(string phase)
        {
            File.WriteAllText(reportPath, $"{elapsed.ElapsedMilliseconds}ms {phase}");
        }
        try
        {
            Phase("discover processor policy");
            var processor = WindowsProcessorEfficiencyPolicy.Discover();
            Phase("construct disconnected reorder window");
            var store = new UiPreferenceStore(reportPath + ".preferences.json");
            var window = new MainWindow(
                processor,
                new WindowsStartupRegistration(),
                localizationSnapshotMode: true,
                preferenceStore: store);
            Phase("constructor complete; apply fixture");
            ApplyControlAvailabilitySnapshotState(window);
            Phase("configure reorder fixture");
            window.ConfigureLiveReorderSmoke();
            window.AppWindow.Resize(new Windows.Graphics.SizeInt32(1120, 900));
            Phase("show reorder window");
            ShowNoninteractiveSnapshotWindow(window);
            // Exercise XAML hit testing on the private test desktop. Native no-activate
            // input guards remain in place; ordinary snapshot windows disable this.
            window.ContentHost.IsHitTestVisible = true;
            ((UIElement)window.Content).IsHitTestVisible = true;
            Phase("wait initial layout");
            await WaitForSnapshotLayoutAsync();
            Phase("verify reorder");
            await window.VerifyLiveReorderSmokeAsync(async name =>
            {
                Phase("wait capture " + name);
                await WaitForSnapshotLayoutAsync();
                Phase("save capture " + name);
                await SaveSnapshotAsync((FrameworkElement)window.Content, reportPath + "." + name + ".png");
                Phase("saved capture " + name);
            }, Phase);
            Phase("close reorder window");
            window.Close();
            Phase("completed");
            Environment.Exit(0);
        }
        catch (Exception exception)
        {
            File.WriteAllText(reportPath, exception.ToString());
            Environment.Exit(1);
        }
    }
}
#endif
