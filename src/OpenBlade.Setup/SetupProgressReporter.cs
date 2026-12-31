using System.Globalization;
using System.IO.Pipes;
using System.Text;

namespace OpenBlade.Setup;

// RecordsDamaged: damaged records keep OpenBlade off or from starting, and this
// Setup can move them. The argument is a SetupRecordsState. RecordsMoved: the
// argument is the folder they are in now.
public enum SetupProgressCode
{
    InspectPayload,
    ReadInstallState,
    RemoveLegacyRegistration,
    StopServiceForReplacement,
    StopTrayAndSessionAgent,
    RemoveDynamicLighting,
    ActivateFiles,
    RegisterDynamicLighting,
    WriteStandaloneUninstaller,
    InstallService,
    VerifyServiceHealth,
    CreateShortcuts,
    WriteBundleOwnership,
    RestorePreviousState,
    ReadUninstallState,
    RemoveShortcuts,
    RemoveService,
    RemoveDynamicLightingAndOwnership,
    RemoveProgramFiles,
    RestoreRegistrationState,
    RemoveSavedData,
    CopyFile,
    CommitFiles,
    RestoreFiles,
    EnsureCpuTemperaturePrerequisite,
    Failure,
    PrepareSetup,
    VerifyPayload,
    RecordsDamaged,
    RecordsMoved,
}

public sealed record SetupProgressEvent
{
    private SetupProgressEvent(SetupProgressCode code, IReadOnlyList<string> arguments)
    {
        Code = code;
        Arguments = arguments;
    }

    public SetupProgressCode Code { get; }
    public IReadOnlyList<string> Arguments { get; }

    public static SetupProgressEvent Create(
        SetupProgressCode code,
        params string[] arguments)
    {
        if (!Enum.IsDefined(code))
        {
            throw new ArgumentOutOfRangeException(nameof(code));
        }

        ArgumentNullException.ThrowIfNull(arguments);
        int expectedArgumentCount = code switch
        {
            SetupProgressCode.CopyFile or SetupProgressCode.RecordsDamaged or SetupProgressCode.RecordsMoved => 1,
            SetupProgressCode.Failure => 4,
            _ => 0,
        };
        if (arguments.Length != expectedArgumentCount)
        {
            throw new ArgumentException(
                $"Progress code {code} requires {expectedArgumentCount} argument(s).",
                nameof(arguments));
        }

        string[] boundedArguments = new string[arguments.Length];
        for (int index = 0; index < arguments.Length; index++)
        {
            string argument = arguments[index]
                ?? throw new ArgumentException("Progress arguments cannot be null.", nameof(arguments));
            boundedArguments[index] = SetupFailureDetails.Sanitize(argument);
        }

        if (code == SetupProgressCode.Failure
            && (!Enum.TryParse(boundedArguments[0], out SetupProgressCode step)
                || !Enum.IsDefined(step) || step == SetupProgressCode.Failure
                || !string.Equals(boundedArguments[0], step.ToString(), StringComparison.Ordinal)
                || (step != SetupProgressCode.CopyFile && boundedArguments[1].Length != 0)))
        {
            throw new ArgumentException("Failure progress must identify a setup step and its applicable argument.", nameof(arguments));
        }

        return new SetupProgressEvent(code, boundedArguments);
    }

    public string ToInvariantDiagnostic() => Code switch
    {
        SetupProgressCode.InspectPayload => "Inspecting and staging the OpenBlade payload",
        SetupProgressCode.ReadInstallState => "Reading the current service, shortcut, and registry state",
        SetupProgressCode.RemoveLegacyRegistration =>
            "Removing superseded OpenBlade sign-in tasks, startup shortcuts, and uninstall registry entries",
        SetupProgressCode.StopServiceForReplacement =>
            "Stopping Windows service OpenBlade for replacement",
        SetupProgressCode.StopTrayAndSessionAgent =>
            "Stopping the OpenBlade tray and Session Agent",
        SetupProgressCode.RemoveDynamicLighting =>
            "Removing Dynamic Lighting package OSSBlade.OpenBlade.DynamicLighting",
        SetupProgressCode.ActivateFiles => "Activating the staged OpenBlade files",
        SetupProgressCode.RegisterDynamicLighting =>
            "Registering Dynamic Lighting package OSSBlade.OpenBlade.DynamicLighting",
        SetupProgressCode.WriteStandaloneUninstaller => "Writing the standalone uninstaller",
        SetupProgressCode.InstallService =>
            "Creating and starting Windows service OpenBlade as LocalSystem",
        SetupProgressCode.VerifyServiceHealth => "Verifying the OpenBlade service health check",
        SetupProgressCode.CreateShortcuts =>
            "Registering OpenBlade sign-in tasks and Start menu shortcuts",
        SetupProgressCode.WriteBundleOwnership =>
            @"Writing HKLM\SOFTWARE\OSSBlade\OpenBlade\Installer registry values",
        SetupProgressCode.RestorePreviousState =>
            "Setup failed; restoring the previous installation state",
        SetupProgressCode.ReadUninstallState => "Reading the installed OpenBlade state",
        SetupProgressCode.RemoveShortcuts =>
            "Removing OpenBlade sign-in tasks and startup shortcuts",
        SetupProgressCode.RemoveService => "Stopping and deleting Windows service OpenBlade",
        SetupProgressCode.RemoveDynamicLightingAndOwnership =>
            @"Removing Dynamic Lighting package OSSBlade.OpenBlade.DynamicLighting and HKLM\SOFTWARE\OSSBlade\OpenBlade\Installer",
        SetupProgressCode.RemoveProgramFiles => @"Removing Program Files\OpenBlade",
        SetupProgressCode.RestoreRegistrationState =>
            "Removal failed; restoring the previous registration state",
        SetupProgressCode.RemoveSavedData =>
            @"Removing ProgramData\OpenBlade and saved per-user OpenBlade settings",
        SetupProgressCode.CopyFile => string.Format(
            CultureInfo.InvariantCulture,
            "Copying {0}",
            Arguments[0]),
        SetupProgressCode.CommitFiles => "Committing the OpenBlade file transaction",
        SetupProgressCode.RestoreFiles => "Restoring the previous OpenBlade files",
        SetupProgressCode.EnsureCpuTemperaturePrerequisite => "Checking and provisioning the CPU temperature prerequisite",
        SetupProgressCode.PrepareSetup => "Preparing OpenBlade setup",
        SetupProgressCode.VerifyPayload => "Verifying the staged OpenBlade files",
        SetupProgressCode.RecordsDamaged => $"The native records are damaged: {Arguments[0]}",
        SetupProgressCode.RecordsMoved => $"The damaged native records are in {Arguments[0]}",
        SetupProgressCode.Failure => $"Setup failed during {Arguments[0]}: {Arguments[2]}"
            + (Arguments[3].Length == 0 ? string.Empty : $"; recovery failed: {Arguments[3]}"),
        _ => Code.ToString(),
    };
}

public interface ISetupProgressReporter : IDisposable
{
    // Whether the steps of this run are also in a setup log.
    bool WritesLog => false;
    void Report(SetupProgressEvent progress);
}

public static class SetupProgressReporterExtensions
{
    public static void Report(
        this ISetupProgressReporter reporter,
        SetupProgressCode code,
        params string[] arguments)
    {
        ArgumentNullException.ThrowIfNull(reporter);
        reporter.Report(SetupProgressEvent.Create(code, arguments));
    }
}

internal sealed class NullSetupProgressReporter : ISetupProgressReporter
{
    public static NullSetupProgressReporter Instance { get; } = new();

    public void Report(SetupProgressEvent progress)
    {
    }

    public void Dispose()
    {
    }
}

internal sealed class TextWriterSetupProgressReporter(
    TextWriter writer,
    IDisposable? ownedResource = null) : ISetupProgressReporter
{
    private readonly Lock sync = new();
    private bool available = true;

    public void Report(SetupProgressEvent progress)
    {
        if (!available)
        {
            return;
        }

        ArgumentNullException.ThrowIfNull(progress);
        string serialized = SetupProgressWireProtocol.Serialize(progress);

        lock (sync)
        {
            if (!available)
            {
                return;
            }

            try
            {
                writer.WriteLine(serialized);
                writer.Flush();
            }
            catch (IOException)
            {
                available = false;
            }
            catch (ObjectDisposedException)
            {
                available = false;
            }
        }
    }

    public void Dispose()
    {
        lock (sync)
        {
            available = false;
            TryDispose(writer);
            TryDispose(ownedResource);
        }
    }

    private static void TryDispose(IDisposable? resource)
    {
        try
        {
            resource?.Dispose();
        }
        catch (IOException)
        {
        }
        catch (ObjectDisposedException)
        {
        }
    }
}

internal static class SetupProgressWireProtocol
{
    internal const string Version = "v1";

    internal static string Serialize(SetupProgressEvent progress)
    {
        ArgumentNullException.ThrowIfNull(progress);
        StringBuilder message = new StringBuilder(Version)
            .Append('|')
            .Append(progress.Code);
        foreach (string argument in progress.Arguments)
        {
            message.Append('|')
                .Append(Convert.ToBase64String(Encoding.UTF8.GetBytes(argument)));
        }
        return message.ToString();
    }
}

internal static class SetupProgressReporter
{
    private const string PipePrefix = "OpenBlade.Setup.Progress.";

    public static ISetupProgressReporter Create(string? pipeName)
    {
        if (!IsValidPipeName(pipeName))
        {
            return NullSetupProgressReporter.Instance;
        }

        NamedPipeClientStream? pipe = null;
        try
        {
            pipe = new NamedPipeClientStream(
                ".",
                pipeName!,
                PipeDirection.Out,
                PipeOptions.Asynchronous);
            pipe.Connect(2000);
            StreamWriter writer = new(
                pipe,
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false),
                bufferSize: 1024,
                leaveOpen: true);
            return new TextWriterSetupProgressReporter(writer, pipe);
        }
        catch (IOException)
        {
            pipe?.Dispose();
            return NullSetupProgressReporter.Instance;
        }
        catch (TimeoutException)
        {
            pipe?.Dispose();
            return NullSetupProgressReporter.Instance;
        }
        catch (UnauthorizedAccessException)
        {
            pipe?.Dispose();
            return NullSetupProgressReporter.Instance;
        }
        catch (InvalidOperationException)
        {
            pipe?.Dispose();
            return NullSetupProgressReporter.Instance;
        }
    }

    internal static bool IsValidPipeName(string? pipeName)
    {
        if (pipeName is null
            || !pipeName.StartsWith(PipePrefix, StringComparison.Ordinal))
        {
            return false;
        }

        string suffix = pipeName[PipePrefix.Length..];
        return Guid.TryParseExact(suffix, "N", out _);
    }
}
