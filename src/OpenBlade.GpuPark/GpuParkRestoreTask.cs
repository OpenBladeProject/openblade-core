using System.Runtime.InteropServices;
using System.Xml.Linq;

namespace OpenBlade.GpuPark;

/// <summary>
/// The scheduled task that brings the NVIDIA driver back after a restart, a crash or a forced power-off. It does
/// not depend on OpenBlade's service.
/// </summary>
internal static class GpuParkRestoreTask
{
    internal const string Name = "OpenBlade GPU Park Restore";
    // Only the system and administrators may see, change or start it.
    private const string SecurityDescriptor = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";
    private static readonly XNamespace Ns = "http://schemas.microsoft.com/windows/2004/02/mit/task";

    internal static string BuildXml(string executable, string arguments, GpuParkRestoreTrigger trigger, DateTimeOffset now)
    {
        var triggers = new XElement(Ns + "Triggers", new XElement(Ns + "BootTrigger", new XElement(Ns + "Enabled", "true")));
        if (trigger != GpuParkRestoreTrigger.Restart)
        {
            triggers.Add(new XElement(Ns + "LogonTrigger", new XElement(Ns + "Enabled", "true")));
        }
        if (trigger == GpuParkRestoreTrigger.Changing)
        {
            triggers.AddFirst(new XElement(Ns + "TimeTrigger",
                new XElement(Ns + "StartBoundary", now.AddMinutes(10).ToString("yyyy-MM-dd'T'HH:mm:sszzz",
                    System.Globalization.CultureInfo.InvariantCulture)),
                new XElement(Ns + "Enabled", "true")));
        }
        return new XDocument(new XElement(Ns + "Task",
            new XAttribute("version", "1.2"),
            new XElement(Ns + "RegistrationInfo", new XElement(Ns + "Description",
                "Brings the NVIDIA graphics driver back after OpenBlade parked the GPU.")),
            triggers,
            new XElement(Ns + "Principals", new XElement(Ns + "Principal",
                new XAttribute("id", "System"),
                new XElement(Ns + "UserId", "S-1-5-18"),
                new XElement(Ns + "RunLevel", "HighestAvailable"))),
            new XElement(Ns + "Settings",
                new XElement(Ns + "MultipleInstancesPolicy", "IgnoreNew"),
                new XElement(Ns + "DisallowStartIfOnBatteries", "false"),
                new XElement(Ns + "StopIfGoingOnBatteries", "false"),
                new XElement(Ns + "StartWhenAvailable", "true"),
                new XElement(Ns + "Enabled", "true"),
                new XElement(Ns + "ExecutionTimeLimit", "PT30M"),
                new XElement(Ns + "Priority", "4")),
            new XElement(Ns + "Actions", new XAttribute("Context", "System"),
                new XElement(Ns + "Exec",
                    new XElement(Ns + "Command", executable),
                    new XElement(Ns + "Arguments", arguments))))).ToString(SaveOptions.DisableFormatting);
    }

    internal static void Register(string name, string xml) => WithRootFolder(folder =>
    {
        object? task = null;
        try
        {
            task = ((dynamic)folder).RegisterTask(name, xml, 6 /* create or update */, null, null,
                5 /* service account */, SecurityDescriptor);
        }
        finally { Release(task); }
    });

    internal static bool Exists(string name)
    {
        bool exists = false;
        WithRootFolder(folder =>
        {
            object? task = null;
            try { task = ((dynamic)folder).GetTask(name); exists = true; }
            catch (Exception exception) when (IsNotFound(exception)) { }
            finally { Release(task); }
        });
        return exists;
    }

    internal static void Delete(string name) => WithRootFolder(folder =>
    {
        try { ((dynamic)folder).DeleteTask(name, 0); }
        catch (Exception exception) when (IsNotFound(exception)) { }
    });

    private static bool IsNotFound(Exception exception) =>
        exception.HResult is unchecked((int)0x80070002) or unchecked((int)0x80070003);

    private static void WithRootFolder(Action<object> action)
    {
        Type type = Type.GetTypeFromProgID("Schedule.Service", throwOnError: true)!;
        object service = Activator.CreateInstance(type)
            ?? throw new InvalidOperationException("The Windows Task Scheduler is unavailable.");
        object? folder = null;
        try
        {
            dynamic scheduler = service;
            scheduler.Connect();
            folder = scheduler.GetFolder("\\");
            action(folder!);
        }
        finally
        {
            Release(folder);
            Release(service);
        }
    }

    private static void Release(object? value)
    {
        if (value is not null && Marshal.IsComObject(value)) { _ = Marshal.FinalReleaseComObject(value); }
    }
}
