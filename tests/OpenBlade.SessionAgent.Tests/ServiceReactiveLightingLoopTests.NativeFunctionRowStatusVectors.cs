using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The Windows-hook function-row status file the Tray reads. Each row drives
// the real managed loop with the real ownership guard and driver coordinator,
// writes what the loop publishes through SnapTapStatusStore, and records the
// file after every step. The native Session Agent's supervisor replays the
// same rows (session_native::function_row::tests::status).
public sealed partial class ServiceReactiveLightingLoopTests
{
    private const string NativeFunctionRowStatuses = "function-row-status-vectors.json";
    private const string RegenerateNativeFunctionRowStatuses = "OPENBLADE_REGENERATE_NATIVE_FUNCTION_ROW_STATUS_VECTORS";

    private const string NativeFunctionRowStatusComment =
        "Recorded by ServiceReactiveLightingLoopTests.NativeFunctionRowStatusVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FUNCTION_ROW_STATUS_VECTORS set to this directory. A step is a patch over basePatch "
        + "over the base status of fn-input-reset-vectors.json, reconnect (the status watcher reconnects), end (the keyboard source ends), "
        + "stop (the Agent stops), hook or razer (the selected backend), owner-holds, owner-uncertain or owner-clear (the Razer "
        + "driver coordinator's hold on the row), or journal-owned, journal-unreadable or journal-clear (its ownership journal). "
        + "Every row starts with the Windows hook selected and one evaluation before its first step. files holds each status "
        + "file by name; expect names that first one and the one after each step, with updatedAt 2026-01-02T03:04:05.678Z and processId 4242; an unreadable "
        + "journal's exception members are cleared.";

    private static readonly DateTimeOffset NativeFunctionRowStatusTime =
        new DateTimeOffset(2026, 1, 2, 3, 4, 5, TimeSpan.Zero).AddMilliseconds(678);

    private const string NativeFunctionRowStatusBase = "{'functionKeyPrimary':1}";

    private const string Model0484 = "'firmware':{'modelNumber':'RZ09-0484'}";

    private static readonly (string Name, string[] Steps)[] NativeFunctionRowStatusRows =
    [
        ("the row follows Driver mode",
            ["{}", "{}", "{'keyboardDriverModeActive':false}", "{'keyboardDriverModeActive':null}", "{}", "stop"]),
        ("the row serves either primary mode", ["{'functionKeyPrimary':0}", "{}"]),
        ("RZ09-0528",
            ["{'firmware':{'modelNumber':'RZ09-0528'}}",
                "{'firmware':{'modelNumber':'RZ09-0528'},'keyboardDriverModeActive':false}", "stop"]),
        ("the row follows verification",
            ["{}", "{'deviceVerified':false}", "{}", "{'firmware':{'modelNumber':'RZ09-9999'}}", "{}"]),
        ("the row reads no control access",
            ["{'controlAccess':1}", "{'writesBlocked':true}", "{}"]),
        ("the default Fn layer serves the row",
            ["{" + Model0484 + "}", "{" + Model0484 + ",'controlAccess':1}", "{" + Model0484 + "}",
                "{" + Model0484 + ",'writesBlocked':true}", "{" + Model0484 + ",'keyboardDriverModeActive':false}", "stop"]),
        ("a reconnect keeps the status",
            ["{}", "reconnect", "{'keyboardDriverModeActive':false}", "reconnect", "{}"]),
        ("a layer reconnect keeps the status", ["{" + Model0484 + "}", "reconnect", "{" + Model0484 + "}"]),
        ("the source ends", ["{}", "end", "{}"]),
        ("the backend changes",
            ["{}", "razer", "{'keyboardDriverModeActive':false}", "hook", "{}", "razer", "stop"]),
        ("the driver holds the row",
            ["{}", "owner-holds", "{'keyboardDriverModeActive':false}", "{}", "owner-clear", "stop"]),
        ("the driver's cleanup is uncertain",
            ["{}", "owner-uncertain", "{}", "razer", "hook", "owner-clear"]),
        ("a live owner's journal waits", ["{}", "journal-owned", "owner-holds", "journal-clear"]),
        ("the journal owns the row", ["{}", "journal-owned", "{}", "journal-clear", "{}", "stop"]),
        ("the journal is unreadable", ["{}", "journal-unreadable", "journal-owned", "journal-clear"]),
        ("the journal outlives the Agent", ["{}", "journal-owned", "stop"]),
    ];

    [Fact]
    public async Task NativeFunctionRowStatusVectors_MatchTheManagedLoop()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeFunctionRowStatuses);
        var rows = new List<string>();
        var files = new JsonObject();
        foreach ((string name, string[] steps) in NativeFunctionRowStatusRows)
        {
            var expect = new JsonArray();
            foreach ((string status, string file) in await RecordFunctionRowStatusAsync(steps))
            {
                files[status] ??= file;
                Assert.Equal(file, (string?)files[status]);
                expect.Add(status);
            }

            var row = new JsonObject
            {
                ["name"] = name,
                ["steps"] = new JsonArray([.. steps.Select(static step => (JsonNode?)step)]),
                ["expect"] = expect,
            };
            rows.Add(row.ToJsonString(FunctionRowStatusJson));
        }

        // One row per line keeps the shared file reviewable in a diff.
        string text = "{\n\"comment\":" + JsonSerializer.Serialize(NativeFunctionRowStatusComment, FunctionRowStatusJson)
            + ",\n\"basePatch\":" + JsonSerializer.Serialize(NativeFunctionRowStatusBase, FunctionRowStatusJson)
            + ",\n\"files\":{\n" + string.Join(",\n", files.Select(static file =>
                JsonSerializer.Serialize(file.Key, FunctionRowStatusJson) + ":" + file.Value!.ToJsonString(FunctionRowStatusJson)))
            + "\n},\n\"rows\":[\n" + string.Join(",\n", rows) + "\n]\n}\n";
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, NativeFunctionRowStatuses), text, new UTF8Encoding(false));
            return;
        }

        Assert.Equal(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, NativeFunctionRowStatuses)), text);
    }

    private static readonly JsonSerializerOptions FunctionRowStatusJson = new()
    {
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
    };

    private static async Task<List<(string Status, string File)>> RecordFunctionRowStatusAsync(string[] steps)
    {
        string baseFrame = PatchedStatusFrame((string)NativeFnInputResetInputs()["base"]!, NativeFunctionRowStatusBase);
        string directory = Path.Combine(Path.GetTempPath(), "OpenBlade-fn-status-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(directory);
        string file = Path.Combine(directory, "status.json");
        string boot = DateTime.UtcNow.AddDays(-1).ToString("O");
        var idle = new SnapTapProcessCoordinator(new StatusOwnerPreference(), () => throw new InvalidOperationException(), static _ => { });
        SnapTapProcessCoordinator owner = idle;
        DiagnosticFailure? journal = null;
        KeyboardInputBackend requested = KeyboardInputBackend.WindowsHook;
        await using var holds = await StatusOwner.StartAsync(uncertain: false);
        await using var uncertain = await StatusOwner.StartAsync(uncertain: true);

        string written = "";
        void Publish(SnapTapRuntimeStatus status)
        {
            SnapTapStatusStore.Write(status with { UpdatedAt = NativeFunctionRowStatusTime, ProcessId = 4242 }, file);
            Volatile.Write(ref written, status.Failure is { } failure
                ? $"{status.State} {failure.Operation} {failure.Reason}"
                : status.State.ToString());
        }

        var client = new WatchClient();
        var factory = new RecordingSourceFactory();
        await using var loop = new ServiceReactiveLightingLoop(client, factory, new ServiceReactiveLightingLoopOptions(
            // Program.cs's effective backend and override, over these owners.
            ReadFunctionRowBackend: () => WindowsFunctionRowOwnershipGuard.SelectBackend(
                requested, owner.CanTransferFunctionRowOwnership, journal),
            ReadFunctionRowStatusOverride: () => owner.FunctionRowWindowsTransferStatus(requested, journal),
            PublishFunctionRowStatus: Publish,
            ExecuteBlade18FnShortcutAsync: static (_, _) => Task.CompletedTask));
        using var cancellation = new CancellationTokenSource();
        Task running = loop.RunAsync(cancellation.Token);
        var files = new List<(string, string)>();
        int delivered = 0;
        try
        {
            await WaitUntilAsync(() => factory.CreateCount == 1 && Volatile.Read(ref written).Length != 0);
            files.Add((written, File.ReadAllText(file)));
            foreach (string step in steps)
            {
                switch (step)
                {
                    case "reconnect":
                        client.Reconnect();
                        delivered++;
                        await WaitUntilAsync(() => client.DeliveryCount == delivered);
                        break;
                    case "end":
                        RecordingSource ended = factory.Last!;
                        ended.Fail(new IOException("The keyboard source ended."));
                        await WaitUntilAsync(() => ended.Disposed && Volatile.Read(ref written) == nameof(SnapTapRuntimeState.Paused));
                        break;
                    case "stop":
                        cancellation.Cancel();
                        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => running);
                        break;
                    case "hook" or "razer":
                        requested = step == "hook" ? KeyboardInputBackend.WindowsHook : KeyboardInputBackend.RazerDriver;
                        loop.InvalidateFunctionRowBackendStatus();
                        break;
                    case "owner-holds" or "owner-uncertain" or "owner-clear":
                        owner = step switch
                        {
                            "owner-holds" => holds.Coordinator,
                            "owner-uncertain" => uncertain.Coordinator,
                            _ => idle,
                        };
                        loop.InvalidateFunctionRowBackendStatus();
                        break;
                    case "journal-owned" or "journal-unreadable" or "journal-clear":
                        journal = InspectStatusJournal(directory, step, boot);
                        if (step == "journal-clear")
                        {
                            owner = idle;
                        }

                        loop.InvalidateFunctionRowBackendStatus();
                        break;
                    default:
                        client.Publish(await DecodeNativeStatusAsync(PatchedStatusFrame(baseFrame, step)));
                        delivered++;
                        await WaitUntilAsync(() => client.DeliveryCount == delivered);
                        break;
                }

                files.Add((written, File.ReadAllText(file)));
            }
        }
        finally
        {
            cancellation.Cancel();
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => running);
            Directory.Delete(directory, recursive: true);
        }

        return files;
    }

    // The real guard over a real journal file.
    private static DiagnosticFailure? InspectStatusJournal(string directory, string step, string boot)
    {
        string path = Path.Combine(directory, "function-row-driver-ownership.json");
        File.Delete(path);
        if (step != "journal-clear")
        {
            File.WriteAllText(path, step == "journal-owned"
                ? JsonSerializer.Serialize(new SnapTapDriverSupervisor.OwnershipJournal(boot, [], KeyboardDriverFeatures.FunctionRow))
                : "{}");
        }

        // The exception's own text and codes are diagnostics of this process.
        return WindowsFunctionRowOwnershipGuard.InspectStartup(directory, () => boot) is { } failure
            ? failure with { ExceptionType = null, HResult = null, NativeErrorCode = null, Message = null, StackTrace = null }
            : null;
    }

    private sealed class StatusOwnerPreference(bool enabled = false) : ISnapTapPreferenceSource
    {
        public bool SnapTapEnabled => enabled;
        public event Action<bool>? SnapTapEnabledChanged { add { } remove { } }
    }

    // A real coordinator whose one helper holds the function row, or left it
    // with the exit code of an uncertain cleanup.
    private sealed class StatusOwner(SnapTapProcessCoordinator coordinator, CancellationTokenSource cancel, Task running)
        : IAsyncDisposable
    {
        public SnapTapProcessCoordinator Coordinator => coordinator;

        public static async Task<StatusOwner> StartAsync(bool uncertain)
        {
            var child = new StatusOwnerChild();
            var coordinator = new SnapTapProcessCoordinator(new StatusOwnerPreference(enabled: true), () => child, static _ => { },
                ownsSharedInput: static () => false, ownsFunctionRowInput: static () => true);
            var cancel = new CancellationTokenSource();
            Task running = coordinator.RunAsync(cancel.Token);
            await WaitUntilAsync(() => coordinator.HasFunctionRowOwner);
            if (uncertain)
            {
                child.Exit(4);
                await WaitUntilAsync(() => coordinator.FunctionRowRecoveryRequired && !coordinator.HasFunctionRowOwner);
            }

            return new(coordinator, cancel, running);
        }

        public async ValueTask DisposeAsync()
        {
            cancel.Cancel();
            await running;
            cancel.Dispose();
        }
    }

    private sealed class StatusOwnerChild : ISnapTapChildProcess
    {
        private readonly TaskCompletionSource completion = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public int Id => 123;
        public bool HasExited => completion.Task.IsCompleted;
        public int ExitCode { get; private set; }
        public Task WaitForExitAsync(CancellationToken cancellationToken) => completion.Task.WaitAsync(cancellationToken);
        public void RequestStop() => Exit(0);
        public void Exit(int code)
        {
            ExitCode = code;
            completion.TrySetResult();
        }

        public void Dispose() { }
    }
}
