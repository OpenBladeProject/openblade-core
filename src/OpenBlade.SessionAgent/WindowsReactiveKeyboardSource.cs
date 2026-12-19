using System.Collections.Concurrent;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent;

public sealed class WindowsReactiveKeyboardSourceFactory : IReactiveKeyboardSourceFactory
{
    public static WindowsReactiveKeyboardSourceFactory Instance { get; } = new();

    public bool CanTransferFunctionRowOwnership =>
        WindowsReactiveKeyboardSource.FunctionRowOwnership.HasNoOutstandingSources;

    private WindowsReactiveKeyboardSourceFactory()
    {
    }

    public IReactiveKeyboardSource Create(ReactiveKeyboardSourceOptions options)
    {
        ArgumentNullException.ThrowIfNull(options);
        if (!options.ObserveOnly && !CanTransferFunctionRowOwnership)
        {
            throw new InvalidOperationException("The previous function-row keyboard hook has not confirmed cleanup.");
        }
        return new WindowsReactiveKeyboardSource(options);
    }
}

/// <summary>
/// Session-local, message-only Raw Input window shared by Reactive lighting and
/// the captured Fn-layer shortcuts. The callbacks emit only anonymous matrix
/// slots or typed shortcut identities, never translated text, window titles,
/// or foreground-process information.
/// </summary>
internal sealed class WindowsReactiveKeyboardSource : IReactiveKeyboardSource
{
    private const uint WindowMessageInput = 0x00FF;
    private const uint WindowMessageInputDeviceChange = 0x00FE;
    private const uint WindowMessageClose = 0x0010;
    private const uint WindowMessageDestroy = 0x0002;
    private const uint RawInputCommand = 0x10000003;
    private const uint RawInputHeaderCommand = 0x10000005;
    private const uint RawInputTypeKeyboard = 1;
    private const uint RawInputTypeHid = 2;
    private const uint RawInputDeviceInputSink = 0x00000100;
    private const uint RawInputDeviceNotify = 0x00002000;
    private const uint RawInputDevicePageOnly = 0x00000020;
    private const uint RawInputDeviceRemove = 0x00000001;
    private const uint RawInputDeviceName = 0x20000007;
    private const int LowLevelKeyboardHook = 13;
    private const uint LowLevelInjectedFlag = 0x00000010;
    private const uint LowLevelAltDownFlag = 0x00000020;
    private const uint WindowMessageKeyDown = 0x0100;
    private const uint WindowMessageKeyUp = 0x0101;
    private const uint WindowMessageSystemKeyDown = 0x0104;
    private const uint WindowMessageSystemKeyUp = 0x0105;
    private const ushort RawKeyboardBreakFlag = 0x0001;
    private const int MaximumRawInputBytes = 64 * 1024;
    private const uint MaximumRawInputDevices = 128;
    private const ushort GenericDesktopUsagePage = 0x0001;
    private const ushort ConsumerUsagePage = 0x000C;
    private const ushort PageOnlyUsage = 0x0000;
    private static readonly nint MessageOnlyWindow = new(-3);
    private static readonly ConcurrentDictionary<nint, WindowsReactiveKeyboardSource>
        Sources = new();
    private static readonly WindowProcedure WindowProcedureCallback = ProcessWindowMessage;
    private static readonly LowLevelKeyboardProcedure KeyboardProcedureCallback =
        ProcessLowLevelKeyboard;
    private static WindowsReactiveKeyboardSource? keyboardHookOwner;
    internal static WindowsFunctionRowOwnershipTracker FunctionRowOwnership { get; } = new();

    private readonly Action<ReactiveKeyPulse> publish;
    private readonly Action<PerformanceShortcutSource> publishPerformanceShortcut;
    private readonly Action<SpecialKeySlot> publishSpecialKey;
    private readonly Func<SpecialKeySlot, bool> shouldOverrideSpecialKey;
    private readonly Action<SpecialKeySlot> publishDefaultLaptopKey;
    private readonly Action<FunctionRowInputEvent> publishFunctionRowInput;
    private readonly Func<FunctionKeyPrimaryMode?> readFunctionKeyPrimaryMode;
    private readonly Func<KeyboardDriverModeObservation> readDriverModeObservation;
    private readonly Func<KeyboardInputBackend> readFunctionRowBackend;
    private readonly bool observeOnly;
    private int windowsFunctionRowHeld;
    private int blade18FunctionRowHeld;
    private readonly Func<GamingModeKeyPolicy> readGamingModeKeyPolicy;
    private readonly Func<RazerBladeInputDeviceKind> readVerifiedInputDeviceKind;
    private readonly Func<byte?> readBlade18KeyboardLayoutId;
    private readonly Func<byte?> readBlade14KeyboardEdition;
    private readonly Func<SpecialKeySlot, bool> readSpecialKeyInputAdmitted;
    private readonly Action<Blade18FnShortcut>? publishBlade18FnShortcut;
    private readonly Func<bool> isBlade18FnInputAdmitted;
    // The Blade18 names predate the shared layer: these fields now serve the
    // verified model's exact Synapse default Fn-layer profile.
    private readonly Func<SynapseDefaultFnLayerProfile?> readDefaultFnLayerProfile;
    private readonly Action<Blade18FnDiagnostic> reportBlade18FnDiagnostic;
    private readonly SynapseFnLayerInputState blade18Fn = new();
    private readonly Blade18DefaultFnInputState blade18Keyboard = new();
    private readonly HashSet<(uint ScanCode, bool Extended)> blade18ConfirmedPresses = [];
    private readonly Action resetFunctionRowInput;
    private readonly Action<ushort, ushort>? observeKeyboardInput;
    private readonly Action? observeKeyboardInputCaughtUp;
    private const uint QueueStatusRawInput = 0x0400;
    private int blade18ResetRequested;
    private readonly RazerBladeFunctionRowInputState functionRowInput = new();
    private readonly SpecialKeyKeyboardSuppressionState specialKeyKeyboardInput = new();
    private readonly GamingModeKeyBlockState gamingModeKeyBlockState = new();
    private readonly LowLevelKeyboardHookHealthTracker hookHealth = new();
    private readonly string windowClassName = $"OpenBlade.Reactive.{Guid.NewGuid():N}";
    private readonly TaskCompletionSource initialization =
        new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly TaskCompletionSource completion =
        new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly Thread messageThread;
    private readonly ConcurrentDictionary<nint, InputDeviceIdentity>
        inputDevices = new();
    private nint rawInputBuffer;
    private int rawInputBufferCapacity;
    private nint windowHandle;
    private uint messageThreadId;
    private bool performanceFunctionKeyPressed;
    private readonly FunctionKeyObservation functionKeyObservation = new();
    private bool dedicatedPerformanceButtonPressed;
    private bool defaultGamingModePressed;
    private bool defaultMicrophoneMutePressed;
    private readonly bool[] specialKeyPressed = new bool[5];
    private readonly WindowsKeyboardHookLifetime keyboardHooks;
    private Exception? messageThreadFailure;
    private int disposed;
    private readonly WindowsFunctionRowOwnershipTracker.Registration? functionRowOwnership;

    internal WindowsReactiveKeyboardSource(ReactiveKeyboardSourceOptions options)
    {
        ArgumentNullException.ThrowIfNull(options);
        publish = options.PublishPulse
            ?? throw new ArgumentNullException(nameof(options.PublishPulse));
        publishPerformanceShortcut = options.PublishPerformanceShortcut
            ?? throw new ArgumentNullException(nameof(options.PublishPerformanceShortcut));
        publishSpecialKey = options.PublishSpecialKey
            ?? throw new ArgumentNullException(nameof(options.PublishSpecialKey));
        shouldOverrideSpecialKey = options.ShouldOverrideSpecialKey
            ?? throw new ArgumentNullException(nameof(options.ShouldOverrideSpecialKey));
        publishDefaultLaptopKey = options.PublishDefaultLaptopKey
            ?? throw new ArgumentNullException(nameof(options.PublishDefaultLaptopKey));
        publishFunctionRowInput = options.PublishFunctionRowInput
            ?? throw new ArgumentNullException(nameof(options.PublishFunctionRowInput));
        readFunctionKeyPrimaryMode = options.ReadFunctionKeyPrimaryMode
            ?? throw new ArgumentNullException(nameof(options.ReadFunctionKeyPrimaryMode));
        readDriverModeObservation = options.ReadDriverModeObservation
            ?? throw new ArgumentNullException(nameof(options.ReadDriverModeObservation));
        readGamingModeKeyPolicy = options.ReadGamingModeKeyPolicy
            ?? throw new ArgumentNullException(nameof(options.ReadGamingModeKeyPolicy));
        readBlade18KeyboardLayoutId = options.ReadBlade18KeyboardLayoutId;
        readBlade14KeyboardEdition = options.ReadBlade14KeyboardEdition;
        readVerifiedInputDeviceKind = options.ReadVerifiedInputDeviceKind
            ?? throw new ArgumentNullException(nameof(options.ReadVerifiedInputDeviceKind));
        readSpecialKeyInputAdmitted = options.IsSpecialKeyInputAdmitted
            ?? throw new ArgumentNullException(nameof(options.IsSpecialKeyInputAdmitted));
        resetFunctionRowInput = options.ResetFunctionRowInput;
        observeKeyboardInput = options.ObserveKeyboardInput;
        observeKeyboardInputCaughtUp = options.ObserveKeyboardInputCaughtUp;
        readFunctionRowBackend = options.ReadFunctionRowBackend;
        observeOnly = options.ObserveOnly;
        publishBlade18FnShortcut = options.PublishBlade18FnShortcut;
        isBlade18FnInputAdmitted = options.IsBlade18FnInputAdmitted ?? (() => false);
        readDefaultFnLayerProfile = options.ReadDefaultFnLayerProfile ?? (() => null);
        reportBlade18FnDiagnostic = options.ReportBlade18FnDiagnostic;
        keyboardHooks = new WindowsKeyboardHookLifetime(CreateKeyboardHook, ReleaseKeyboardHook);
        messageThread = new Thread(RunMessageWindow)
        {
            IsBackground = true,
            Name = "OpenBlade Reactive input",
        };
        functionRowOwnership = observeOnly ? null : FunctionRowOwnership.Begin();
        try
        {
            messageThread.Start();
        }
        catch
        {
            // Thread.Start failed before the native worker could submit a hook.
            functionRowOwnership?.Complete(hookCleanupConfirmed: true, hasActiveKeys: false);
            throw;
        }
        try
        {
            initialization.Task.WaitAsync(TimeSpan.FromSeconds(5)).GetAwaiter().GetResult();
        }
        catch
        {
            Dispose();
            throw;
        }
    }

    public Task Completion => completion.Task;

    public bool HasActiveFunctionRowKeys => Volatile.Read(ref windowsFunctionRowHeld) != 0
        || Volatile.Read(ref blade18FunctionRowHeld) != 0;

    public bool CanTransferFunctionRowOwnership => observeOnly
        || functionRowOwnership?.CanTransferOwnership(
            Volatile.Read(ref disposed) == 0
            && Volatile.Read(ref messageThreadFailure) is null
            && !completion.Task.IsCompleted
            && !HasActiveFunctionRowKeys) == true;

    internal bool FunctionKeyPressed => functionKeyObservation.Pressed;

    internal bool FunctionKeyKnown => functionKeyObservation.Known;

    internal bool? FunctionKeyState => functionKeyObservation.Read();

    // Status polling only reports whether an observation is available.
    // Each intercepted stroke still verifies the session and collection.
    // The driver Fn reads run on every stroke: static lambdas over this source allocate nothing.
    internal bool IsDriverFunctionKeyKnown(RazerBladeInputDeviceKind expectedDevice) =>
        IsDriverFunctionKeyKnown(CanReadDriverFunctionKeyState(expectedDevice), expectedDevice, this,
            static source => source.isBlade18FnInputAdmitted(), static source => source.blade18Fn.Read().HasValue,
            static source => source.functionKeyObservation.Known);

    // The driver reads below are static so the native port's vectors record them from this class.
    internal static bool IsDriverFunctionKeyKnown<TState>(bool canRead, RazerBladeInputDeviceKind expectedDevice,
        TState state, Func<TState, bool> blade18Admitted, Func<TState, bool> blade18Known,
        Func<TState, bool> functionKeyKnown) =>
        canRead
        && (expectedDevice == RazerBladeInputDeviceKind.Rz09_0484
            ? blade18Admitted(state) && blade18Known(state)
            : functionKeyKnown(state));

    internal bool? ReadDriverFunctionKeyState(RazerBladeInputDeviceKind expectedDevice) =>
        ReadDriverFunctionKeyState(CanReadDriverFunctionKeyState(expectedDevice), expectedDevice,
            (Source: this, Expected: expectedDevice),
            static state => state.Source.functionKeyObservation.Read(),
            // The driver subscription identifies the keyboard. Revalidate the
            // separate Fn collection and local session before using its snapshot.
            static state => state.Source.blade18Fn.ReadAdmitted(collection =>
                state.Source.isBlade18FnInputAdmitted() && IsLocalInputSession()
                && TryResolveInputDevice(collection) == state.Expected));

    internal static bool? ReadDriverFunctionKeyState<TState>(bool canRead, RazerBladeInputDeviceKind expectedDevice,
        TState state, Func<TState, bool?> functionKey, Func<TState, bool?> blade18FunctionKey)
    {
        if (!canRead)
        {
            return null;
        }
        return expectedDevice != RazerBladeInputDeviceKind.Rz09_0484 ? functionKey(state) : blade18FunctionKey(state);
    }

    private bool CanReadDriverFunctionKeyState(RazerBladeInputDeviceKind expectedDevice) =>
        CanReadDriverFunctionKeyState(Volatile.Read(ref disposed) != 0, completion.Task.IsCompleted,
            expectedDevice, this, static source => Volatile.Read(ref source.blade18ResetRequested) != 0,
            static source => source.readVerifiedInputDeviceKind());

    internal static bool CanReadDriverFunctionKeyState<TState>(bool disposed, bool completed,
        RazerBladeInputDeviceKind expectedDevice, TState state, Func<TState, bool> blade18ResetRequested,
        Func<TState, RazerBladeInputDeviceKind> verifiedDevice) =>
        !disposed && !completed
        && (expectedDevice != RazerBladeInputDeviceKind.Rz09_0484 || !blade18ResetRequested(state))
        && verifiedDevice(state) == expectedDevice;

    public void ResetFunctionPInput()
    {
        ResetFunctionKeyKnowledge(functionKeyObservation, blade18Fn);
        Interlocked.Exchange(ref blade18ResetRequested, 1);
    }

    // Status, driver-mode and device arrival or removal resets treat Blade 16
    // Fn like a fresh start, released, so the F-row prompt does not return and
    // a missed release cannot stick. Unlike this helper, the Windows hook never
    // resets and keeps a held Fn. RZ09-0484 binds Fn to the collection that
    // first reports it, so it has no collection to seed and stays unknown.
    internal static void ResetFunctionKeyKnowledge(FunctionKeyObservation functionKey,
        SynapseFnLayerInputState blade18)
    {
        functionKey.AssumeReleased();
        blade18.InvalidateKnowledge();
    }

    private bool ReadBlade18Admission()
    {
        if (Interlocked.Exchange(ref blade18ResetRequested, 0) != 0)
        {
            blade18Fn.Reset();
            CancelBlade18Input();
        }
        // On Driver-mode models the firmware handles Fn itself in Normal mode,
        // so the layer acts only while confirmed Driver mode hands Fn to the host.
        bool admitted = readDefaultFnLayerProfile() is { } profile
            && isBlade18FnInputAdmitted()
            && (!profile.DriverModeOwnsFunctionRow
                || readDriverModeObservation().AllowsFunctionRowInterception);
        if (!admitted)
        {
            blade18Fn.Invalidate();
            CancelBlade18Input();
        }
        return admitted;
    }

    private void CancelBlade18Input()
    {
        blade18Keyboard.Cancel();
        if (blade18ConfirmedPresses.Count > 0)
        {
            blade18ConfirmedPresses.Clear();
            resetFunctionRowInput();
        }
    }

    private void ConfirmBlade18Input(Blade18DefaultFnInputEvent input, bool extended)
    {
        var key = (input.ScanCode, extended);
        if (input.Phase == FunctionRowInputPhase.Down)
        {
            blade18ConfirmedPresses.Add(key);
        }
        else if (input.Phase == FunctionRowInputPhase.Up)
        {
            if (!blade18ConfirmedPresses.Remove(key))
            {
                return;
            }
        }
        else if (!blade18ConfirmedPresses.Contains(key))
        {
            return;
        }
        PublishBlade18Input(input);
    }

    internal static Blade18FnReportObservation ObserveBlade18FnReport(
        SynapseFnLayerInputState state,
        SynapseFnLayerDevice device,
        nint collection,
        ReadOnlySpan<byte> report,
        bool admitted,
        Action<Blade18FnDiagnostic> reportDiagnostic)
    {
        Blade18FnReportObservation observation = state.ObserveHid(
            device,
            collection,
            report,
            admitted);
        Blade18FnDiagnostic? diagnostic = observation switch
        {
            Blade18FnReportObservation.FirstReleased or Blade18FnReportObservation.Released =>
                new(Blade18FnDiagnosticStage.FnReportObserved, Phase: FunctionRowInputPhase.Up),
            Blade18FnReportObservation.Pressed =>
                new(Blade18FnDiagnosticStage.FnReportObserved, Phase: FunctionRowInputPhase.Down),
            _ => null,
        };
        if (diagnostic is not null)
        {
            ReportBlade18FnDiagnostic(reportDiagnostic, diagnostic);
        }
        return observation;
    }

    internal static void EmitAndRouteConfirmedBlade18Shortcut(
        Blade18DefaultFnInputEvent input,
        bool extended,
        Action<Blade18FnDiagnostic> reportDiagnostic,
        Action<Blade18DefaultFnInputEvent, bool> route)
    {
        if (TryGetBlade18FnShortcut(input.Action, out Blade18FnShortcut shortcut))
        {
            ReportBlade18FnDiagnostic(
                reportDiagnostic,
                new(
                    Blade18FnDiagnosticStage.HookConfirmed,
                    shortcut,
                    input.Phase));
        }
        route(input, extended);
    }

    /// <summary>
    /// Fn+P, Fn+R and Fn+T still act when the hook let the key through, for
    /// example because another keyboard makes suppression ambiguous. The Raw
    /// Input packet itself proves the press came from the verified laptop
    /// keyboard. Other Fn-layer keys pass through without an action, so they
    /// never produce both the key and its shortcut.
    /// </summary>
    internal static bool TryCreatePassThroughFnShortcut(
        Blade18DefaultFnAction action,
        SynapseFnLayerDevice device,
        bool admitted,
        bool functionHeld,
        out Blade18FnShortcut shortcut) =>
        TryGetBlade18FnShortcut(action, out shortcut)
        && admitted
        && functionHeld
        && device.Profile is { } profile
        && profile.Allows(Blade18FnActionExecutor.ToLayerShortcut(shortcut));

    private void PublishPassThroughFnShortcut(Blade18FnShortcut shortcut)
    {
        ReportBlade18FnDiagnostic(
            reportBlade18FnDiagnostic,
            new(Blade18FnDiagnosticStage.PassThroughRawInputConfirmed, shortcut, FunctionRowInputPhase.Down));
        if (shortcut == Blade18FnShortcut.Performance)
        {
            publishPerformanceShortcut(PerformanceShortcutSource.FunctionP);
        }
        else
        {
            publishBlade18FnShortcut?.Invoke(shortcut);
        }
    }

    internal static bool TryGetBlade18FnShortcut(
        Blade18DefaultFnAction action,
        out Blade18FnShortcut shortcut)
    {
        shortcut = action switch
        {
            Blade18DefaultFnAction.Performance => Blade18FnShortcut.Performance,
            Blade18DefaultFnAction.RefreshRate => Blade18FnShortcut.RefreshRate,
            Blade18DefaultFnAction.Touchpad => Blade18FnShortcut.Touchpad,
            _ => default,
        };
        return action is Blade18DefaultFnAction.Performance
            or Blade18DefaultFnAction.RefreshRate
            or Blade18DefaultFnAction.Touchpad;
    }

    private static void ReportBlade18FnDiagnostic(
        Action<Blade18FnDiagnostic> reportDiagnostic,
        Blade18FnDiagnostic diagnostic)
    {
        try
        {
            reportDiagnostic(diagnostic);
        }
        catch
        {
            // Diagnostics must not affect input gating or suppression.
        }
    }

    private void PublishBlade18Input(Blade18DefaultFnInputEvent input)
    {
        if (input.Phase != FunctionRowInputPhase.Up
            && !AllowsBlade18DefaultFunctionRow(input.ScanCode, readFunctionRowBackend()))
        {
            return;
        }
        if (input.Action is Blade18DefaultFnAction.Performance
            or Blade18DefaultFnAction.RefreshRate or Blade18DefaultFnAction.Touchpad)
        {
            if (input.Phase == FunctionRowInputPhase.Up)
            {
                if (input.Action == Blade18DefaultFnAction.Performance)
                {
                    publishPerformanceShortcut(PerformanceShortcutSource.FunctionP);
                }
                else
                {
                    publishBlade18FnShortcut?.Invoke(input.Action == Blade18DefaultFnAction.RefreshRate
                        ? Blade18FnShortcut.RefreshRate : Blade18FnShortcut.Touchpad);
                }
            }
            return;
        }
        FunctionRowAction action = input.Action switch
        {
            Blade18DefaultFnAction.VolumeMute => FunctionRowAction.VolumeMute,
            Blade18DefaultFnAction.VolumeDown => FunctionRowAction.VolumeDown,
            Blade18DefaultFnAction.VolumeUp => FunctionRowAction.VolumeUp,
            Blade18DefaultFnAction.Project => FunctionRowAction.Project,
            Blade18DefaultFnAction.PreviousTrack => FunctionRowAction.PreviousTrack,
            Blade18DefaultFnAction.PlayPause => FunctionRowAction.PlayPause,
            Blade18DefaultFnAction.NextTrack => FunctionRowAction.NextTrack,
            Blade18DefaultFnAction.DisplayBrightnessDown => FunctionRowAction.DisplayBrightnessDown,
            Blade18DefaultFnAction.DisplayBrightnessUp => FunctionRowAction.DisplayBrightnessUp,
            Blade18DefaultFnAction.KeyboardBrightnessDown => FunctionRowAction.KeyboardBrightnessDown,
            Blade18DefaultFnAction.KeyboardBrightnessUp => FunctionRowAction.KeyboardBrightnessUp,
            Blade18DefaultFnAction.PrintScreen => FunctionRowAction.PrintScreen,
            Blade18DefaultFnAction.PageUp => FunctionRowAction.PageUp,
            Blade18DefaultFnAction.Home => FunctionRowAction.Home,
            Blade18DefaultFnAction.PageDown => FunctionRowAction.PageDown,
            Blade18DefaultFnAction.End => FunctionRowAction.End,
            Blade18DefaultFnAction.Insert => FunctionRowAction.Insert,
            _ => throw new InvalidOperationException("Unknown Blade 18 Fn action."),
        };
        publishFunctionRowInput(new(input.ScanCode, action, input.Phase));
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
        {
            return;
        }

        ResetFunctionPInput();
        nint handle = Volatile.Read(ref windowHandle);
        bool closePosted = handle != 0 && PostMessage(handle, WindowMessageClose, 0, 0);
        if (!closePosted && Volatile.Read(ref messageThreadId) is uint threadId and not 0)
        {
            _ = PostThreadMessage(threadId, 0x0012, 0, 0); // WM_QUIT
        }

        if (GetCurrentThreadId() != Volatile.Read(ref messageThreadId)
            && !messageThread.Join(TimeSpan.FromSeconds(5)))
        {
            Trace.TraceWarning("Reactive input message window did not stop promptly.");
        }
    }

    private void RunMessageWindow()
    {
        nint module = 0;
        bool classRegistered = false;
        bool inputRegistered = false;
        try
        {
            messageThreadId = GetCurrentThreadId();
            module = GetModuleHandle(null);
            if (module == 0)
            {
                throw new Win32Exception(Marshal.GetLastWin32Error());
            }

            var windowClass = new WindowClass
            {
                Size = checked((uint)Marshal.SizeOf<WindowClass>()),
                Instance = module,
                Procedure = WindowProcedureCallback,
                ClassName = windowClassName,
            };
            if (RegisterClassEx(ref windowClass) == 0)
            {
                throw new Win32Exception(
                    Marshal.GetLastWin32Error(),
                    "Unable to register the Reactive input message window.");
            }
            classRegistered = true;

            nint created = CreateWindowEx(
                0,
                windowClassName,
                string.Empty,
                0,
                0,
                0,
                0,
                0,
                MessageOnlyWindow,
                0,
                module,
                0);
            if (created == 0)
            {
                throw new Win32Exception(
                    Marshal.GetLastWin32Error(),
                    "Unable to create the Reactive input message window.");
            }

            windowHandle = created;
            Sources[created] = this;
            RegisterRawInput(created, RawInputDeviceInputSink | RawInputDeviceNotify);
            inputRegistered = true;
            if (!observeOnly)
            {
                if (Interlocked.CompareExchange(ref keyboardHookOwner, this, null) is not null)
                {
                    throw new InvalidOperationException(
                        "A special-key keyboard hook is already active in this session agent.");
                }
                _ = keyboardHooks.InstallOrReplace();
            }
            functionRowOwnership?.ConfirmActive();
            initialization.TrySetResult();

            while (messageThreadFailure is null)
            {
                int result = GetMessage(out WindowMessage message, 0, 0, 0);
                if (result == 0)
                {
                    break;
                }
                if (result < 0)
                {
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                }

                _ = TranslateMessage(ref message);
                _ = DispatchMessage(ref message);
                // Tell the delivery check that every keyboard packet Windows has
                // queued for this thread so far has been reported.
                if (observeKeyboardInputCaughtUp is not null
                    && ((GetQueueStatus(QueueStatusRawInput) >> 16) & QueueStatusRawInput) == 0)
                {
                    try
                    {
                        observeKeyboardInputCaughtUp();
                    }
                    catch (Exception exception) when (exception is not OutOfMemoryException)
                    {
                        // Without a catch-up the delivery check counts no pumps, so it
                        // never reports a loss; Fn handling here is unaffected.
                        Trace.TraceWarning("Keyboard input catch-up observer failed: {0}", exception.GetType().Name);
                    }
                }
            }
        }
        catch (Exception exception)
        {
            initialization.TrySetException(exception);
            messageThreadFailure = exception;
            if (Volatile.Read(ref disposed) == 0)
            {
                DiagnosticTrace.TraceException(
                    "OpenBlade.SessionAgent.WindowsReactiveKeyboardSource",
                    "RunMessageThread",
                    exception);
            }
        }
        finally
        {
            ResetFunctionPInput();
            // A source whose thread is exiting no longer observes Fn reports.
            functionKeyObservation.Invalidate();
            bool hookCleanupConfirmed = keyboardHooks.ReleaseAll();
            Interlocked.CompareExchange(ref keyboardHookOwner, null, this);
            ReleaseRawInputBuffer();
            if (inputRegistered)
            {
                try
                {
                    RegisterRawInput(0, RawInputDeviceRemove);
                }
                catch (Win32Exception exception)
                {
                    DiagnosticTrace.TraceException(
                        "OpenBlade.SessionAgent.WindowsReactiveKeyboardSource",
                        "UnregisterRawInput",
                        exception);
                }
            }

            nint handle = Interlocked.Exchange(ref windowHandle, 0);
            if (handle != 0)
            {
                Sources.TryRemove(handle, out _);
                _ = DestroyWindow(handle);
            }
            if (classRegistered)
            {
                _ = UnregisterClass(windowClassName, module);
            }

            // A failed unhook or an abandoned suppressed press remains unsafe even
            // after Completion faults or the global callback owner is cleared.
            functionRowOwnership?.Complete(hookCleanupConfirmed, HasActiveFunctionRowKeys);
            GC.KeepAlive(KeyboardProcedureCallback);

            initialization.TrySetException(
                new InvalidOperationException("Reactive input stopped before initialization."));
            if (messageThreadFailure is { } failure)
            {
                completion.TrySetException(failure);
            }
            else
            {
                completion.TrySetResult();
            }
        }
    }

    private static nint ProcessWindowMessage(
        nint window,
        uint message,
        nuint windowParameter,
        nint messageParameter)
    {
        if (message == WindowMessageInput
            && Sources.TryGetValue(window, out WindowsReactiveKeyboardSource? source)
            && Volatile.Read(ref source.disposed) == 0)
        {
            try
            {
                source.ProcessRawInput(
                    messageParameter,
                    unchecked((uint)GetMessageTime()));
            }
            catch (Exception exception)
            {
                source.ResetFunctionPInput();
                // A failed packet may have hidden an Fn transition.
                source.functionKeyObservation.Invalidate();
                Trace.TraceError(
                    "Reactive keyboard packet processing failed: {0}",
                    exception.GetType().Name);
            }
        }
        else if (message == WindowMessageInputDeviceChange
            && Sources.TryGetValue(window, out WindowsReactiveKeyboardSource? changedSource))
        {
            // Raw Input device handles can be replaced across sleep, reconnect,
            // and driver restarts. Never retain an identity decision for a
            // handle after Windows reports either arrival or removal.
            changedSource.inputDevices.TryRemove(messageParameter, out _);
            changedSource.ResetFunctionPInput();
            changedSource.CancelBlade18InputForTopology();
        }
        else if (message == WindowMessageClose)
        {
            _ = DestroyWindow(window);
            return 0;
        }
        else if (message == WindowMessageDestroy)
        {
            Sources.TryRemove(window, out _);
            PostQuitMessage(0);
            return 0;
        }

        return DefWindowProc(window, message, windowParameter, messageParameter);
    }

    private static nint ProcessLowLevelKeyboard(
        int code,
        nuint windowParameter,
        nint messageParameter)
    {
        WindowsReactiveKeyboardSource? owner = Volatile.Read(ref keyboardHookOwner);
        // Low-level hooks arrive as sent messages; Windows can deliver them
        // before GetMessage retrieves the posted WM_QUIT. A terminal source
        // must pass through without actions or suppression during cleanup.
        if (owner?.messageThreadFailure is not null)
        {
            return CallNextHookEx(0, code, windowParameter, messageParameter);
        }
        if (code >= 0
            && owner is not null
            && windowParameter is
                WindowMessageKeyDown or
                WindowMessageKeyUp or
                WindowMessageSystemKeyDown or
                WindowMessageSystemKeyUp)
        {
            LowLevelKeyboardInput input =
                Marshal.PtrToStructure<LowLevelKeyboardInput>(messageParameter);
            if ((input.Flags & LowLevelInjectedFlag) == 0)
            {
                bool keyDown = windowParameter is
                    WindowMessageKeyDown or WindowMessageSystemKeyDown;
                owner.hookHealth.Record(input.ScanCode, keyDown, input.Time);
                if (owner.gamingModeKeyBlockState.ShouldSuppress(
                    input.VirtualKey,
                    keyDown,
                    owner.readGamingModeKeyPolicy(),
                    altContext: (input.Flags & LowLevelAltDownFlag) != 0))
                {
                    return 1;
                }
                if (owner.specialKeyKeyboardInput.ShouldSuppress(
                    input.VirtualKey,
                    keyDown,
                    owner.performanceFunctionKeyPressed,
                    owner.readVerifiedInputDeviceKind(),
                    owner.readSpecialKeyInputAdmitted,
                    owner.shouldOverrideSpecialKey,
                    out SpecialKeySlot? triggeredSpecialKey))
                {
                    if (triggeredSpecialKey is { } specialKey)
                    {
                        owner.specialKeyPressed[(int)specialKey] = true;
                        owner.publishSpecialKey(specialKey);
                    }
                    return 1;
                }
                // The low-level callback precedes the async-state update, so
                // the high bit distinguishes a held repeat from a new down
                // whose earlier release was never observed.
                bool keyWasAlreadyDown = keyDown
                    && (GetAsyncKeyState(checked((int)input.VirtualKey)) & 0x8000) != 0;
                bool blade18Admitted = owner.ReadBlade18Admission();
                bool extendedKey = (input.Flags & 0x01) != 0;
                bool blade18Suppressed = ProcessBlade18KeyboardInput(
                    owner.blade18Keyboard,
                    input.ScanCode,
                    extended: extendedKey,
                    keyDown,
                    keyWasAlreadyDown,
                    owner.blade18Fn.FunctionHeld,
                    blade18Admitted && AllowsBlade18DefaultFunctionRow(
                        input.ScanCode, owner.readFunctionRowBackend())
                        && Blade18DefaultFnInputState.ProfileAssigns(
                            owner.readDefaultFnLayerProfile(), input.ScanCode, extendedKey),
                    owner.HasExclusiveDefaultFnLayerKeyboard,
                    owner.CancelBlade18InputForSharedKeyboard,
                    out Blade18DefaultFnInputEvent? blade18Event);
                Volatile.Write(ref owner.blade18FunctionRowHeld,
                    owner.blade18Keyboard.HasActiveFunctionRowKeys ? 1 : 0);
                if (blade18Suppressed)
                {
                    // Windows sends no Raw Input packet for an edge a
                    // low-level hook blocks, so the hook edge is the only
                    // confirmation there will be. The fresh exclusive-keyboard
                    // check made before suppressing it ties it to the laptop.
                    if (blade18Event is { } confirmed)
                    {
                        try
                        {
                            EmitAndRouteConfirmedBlade18Shortcut(
                                confirmed,
                                extendedKey,
                                owner.reportBlade18FnDiagnostic,
                                owner.ConfirmBlade18Input);
                        }
                        catch (Exception exception)
                        {
                            // An exception must not unwind out of the hook.
                            // Drop the press's action; the key stays swallowed.
                            owner.CancelBlade18Input();
                            Trace.TraceError(
                                "Default Fn layer action routing failed: {0}",
                                exception.GetType().Name);
                        }
                    }
                    return 1;
                }
                bool suppressFunctionRow = FunctionRowKeyboardHookProcessor.Process(
                    owner.functionRowInput,
                    owner.readVerifiedInputDeviceKind(),
                    input.ScanCode,
                    keyDown,
                    keyWasAlreadyDown,
                    owner.performanceFunctionKeyPressed,
                    owner.readFunctionKeyPrimaryMode(),
                    FunctionRowKeyboardHookProcessor.ShouldAdmitNewPress(
                        owner.readFunctionRowBackend(), owner.readDriverModeObservation()),
                    owner.publishFunctionRowInput);
                Volatile.Write(ref owner.windowsFunctionRowHeld,
                    owner.functionRowInput.HasActiveKeys ? 1 : 0);
                if (suppressFunctionRow)
                {
                    return 1;
                }
            }
        }

        return CallNextHookEx(0, code, windowParameter, messageParameter);
    }

    internal static bool AllowsBlade18DefaultFunctionRow(uint scanCode, KeyboardInputBackend backend) =>
        scanCode is not (>= 0x3B and <= 0x44 or 0x57 or 0x58)
        || backend == KeyboardInputBackend.WindowsHook;

    internal static bool ReconcileBlade18PassedThroughEdge(
        Blade18DefaultFnInputState state,
        uint scanCode,
        bool extended,
        bool keyDown,
        KeyboardInputBackend backend,
        out Blade18DefaultFnInputEvent? release,
        out bool reinstallHook)
    {
        // A backend handoff can leave an existing Windows press to drain.
        // Only keys owned by the Windows hook can start recovery.
        bool ownsKey = AllowsBlade18DefaultFunctionRow(scanCode, backend);
        bool reconciled = state.ReconcilePassedThroughEdge(
            scanCode, extended, keyDown, ownsKey, out release);
        reinstallHook = reconciled && ownsKey;
        return reconciled;
    }

    internal static bool ProcessBlade18KeyboardInput(
        Blade18DefaultFnInputState state,
        uint scanCode,
        bool extended,
        bool keyDown,
        bool keyWasAlreadyDown,
        bool functionHeld,
        bool admitted,
        Func<bool> hasExclusiveKeyboard,
        Action cancelForTopology,
        out Blade18DefaultFnInputEvent? inputEvent)
    {
        // This backend lacks a verified per-device suppression or Driver-mode
        // path. Check fresh topology before swallowing any global hook edge,
        // including repeats/releases latched while topology was still valid.
        if (state.MaySuppress(scanCode, extended, keyDown, keyWasAlreadyDown, functionHeld, admitted)
            && !hasExclusiveKeyboard())
        {
            state.PassThroughAllPresses();
            cancelForTopology();
            admitted = false;
        }
        return state.Process(scanCode, extended, keyDown, keyWasAlreadyDown,
            functionHeld, admitted, out inputEvent);
    }

    private void CancelBlade18InputForTopology()
    {
        blade18Fn.Invalidate();
        CancelBlade18InputForSharedKeyboard();
    }

    /// <summary>
    /// Another keyboard makes hook suppression ambiguous, but not the laptop's
    /// own Fn snapshot, which still identifies Raw Input Fn shortcuts.
    /// </summary>
    private void CancelBlade18InputForSharedKeyboard()
    {
        blade18Keyboard.PassThroughAllPresses();
        CancelBlade18Input();
    }

    private bool HasExclusiveDefaultFnLayerKeyboard()
    {
        SynapseDefaultFnLayerProfile? profile = readDefaultFnLayerProfile();
        return profile is not null && HasExclusiveBlade18Keyboard(
            IsLocalInputSession(),
            GetRawInputDeviceList,
            handle => ClassifyTopologyKeyboard(handle, profile),
            static reason => Trace.TraceInformation("Default Fn layer interception paused: {0}", reason));
    }

    private static KeyboardTopologyRole? ClassifyTopologyKeyboard(
        nint handle,
        SynapseDefaultFnLayerProfile profile)
    {
        if (TryReadInputDeviceName(handle) is not { } name)
        {
            return null;
        }
        if (InputDeviceIdentity.FromPath(name).IsDefaultFnLayerDevice(profile))
        {
            return KeyboardTopologyRole.LaptopKeyboard;
        }
        return PlatformKeyboardDevice.IsPlatformDevice(name) switch
        {
            true => KeyboardTopologyRole.PlatformDevice,
            false => KeyboardTopologyRole.Other,
            null => null,
        };
    }

    internal enum KeyboardTopologyRole
    {
        /// <summary>The verified model's exact laptop keyboard.</summary>
        LaptopKeyboard,

        /// <summary>
        /// A built-in ACPI platform button collection, such as the Intel HID
        /// event filter. It cannot be a second keyboard someone types on.
        /// </summary>
        PlatformDevice,

        /// <summary>Any other keyboard, including USB, Bluetooth and software keyboards.</summary>
        Other,
    }

    /// <param name="classifyKeyboard">
    /// The role of a keyboard-type Raw Input device, or null when its identity
    /// or ancestry could not be read.
    /// </param>
    internal static bool HasExclusiveBlade18Keyboard(
        bool localSession,
        RawInputDeviceListReader readDevices,
        Func<nint, KeyboardTopologyRole?> classifyKeyboard,
        Action<string>? reportUnavailable = null)
    {
        // RDP devices are omitted from GetRawInputDeviceList, so a confirmed
        // local session is necessary even when the list contains only the laptop.
        if (!localSession)
        {
            reportUnavailable?.Invoke("The input session is remote or could not be verified as local.");
            return false;
        }
        uint count = 0;
        uint entrySize = checked((uint)Marshal.SizeOf<RawInputDeviceListEntry>());
        if (readDevices(null, ref count, entrySize) != 0
            || count == 0 || count > MaximumRawInputDevices)
        {
            reportUnavailable?.Invoke("The Raw Input device count failed or was outside the supported bounds.");
            return false;
        }
        var devices = new RawInputDeviceListEntry[count];
        uint returned = readDevices(devices, ref count, entrySize);
        // Success returns the number written; count can remain the original
        // capacity when a device disappears between the two calls.
        if (returned == 0 || returned > devices.Length)
        {
            reportUnavailable?.Invoke("The Raw Input device list failed or changed during enumeration.");
            return false;
        }
        bool foundKeyboard = false;
        for (int index = 0; index < returned; index++)
        {
            RawInputDeviceListEntry device = devices[index];
            if (device.Type != RawInputTypeKeyboard)
            {
                continue;
            }
            KeyboardTopologyRole? role = device.Device == 0 ? null : classifyKeyboard(device.Device);
            if (role == KeyboardTopologyRole.PlatformDevice)
            {
                continue;
            }
            if (role != KeyboardTopologyRole.LaptopKeyboard)
            {
                reportUnavailable?.Invoke(role is null
                    ? "A keyboard identity could not be verified."
                    : "Another keyboard is present.");
                return false;
            }
            foundKeyboard = true;
        }
        if (!foundKeyboard)
        {
            reportUnavailable?.Invoke("No laptop keyboard was found in the Raw Input device list.");
        }
        return foundKeyboard;
    }

    private static bool IsLocalInputSession()
    {
        const int currentSession = -1;
        const int clientProtocolType = 16;
        nint buffer = 0;
        try
        {
            return WTSQuerySessionInformation(0, currentSession, clientProtocolType,
                    out buffer, out uint bytes)
                && buffer != 0 && bytes == sizeof(ushort)
                && Marshal.ReadInt16(buffer) == 0;
        }
        finally
        {
            if (buffer != 0)
            {
                WTSFreeMemory(buffer);
            }
        }
    }

    private void InvalidateBlade18Packet()
    {
        // A malformed Raw Input packet may have hidden an Fn transition.
        functionKeyObservation.Invalidate();
        blade18Fn.Invalidate();
        CancelBlade18Input();
    }

    private void ProcessRawInput(nint rawInputHandle, uint messageTime)
    {
        uint headerSize = checked((uint)Marshal.SizeOf<RawInputHeader>());
        uint headerBytes = headerSize;
        var header = new RawInputHeader();
        uint headerResult = GetRawInputHeader(
            rawInputHandle,
            RawInputHeaderCommand,
            ref header,
            ref headerBytes,
            headerSize);
        if (headerResult == uint.MaxValue)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }
        if (headerResult < headerSize
            || headerBytes < headerSize
            || header.Size < headerSize
            || header.Size > MaximumRawInputBytes)
        {
            InvalidateBlade18Packet();
            return;
        }

        _ = TryGetInputIdentity(header.Device, out InputDeviceIdentity identity);
        RazerBladeInputDeviceKind deviceKind = identity.Kind;
        SynapseDefaultFnLayerProfile? fnProfile = readDefaultFnLayerProfile();
        SynapseDefaultFnLayerProfile? keyboardProfile =
            SynapseDefaultFnLayerCatalog.FindByUsbProductId(identity.RazerProductId);
        var fnLayerDevice = new SynapseFnLayerDevice(
            identity.IsDefaultFnLayerDevice(fnProfile) ? fnProfile : null,
            keyboardProfile is not null,
            keyboardProfile?.DriverModeOwnsFunctionRow == true);
        bool targetDevice = deviceKind != RazerBladeInputDeviceKind.Unsupported || fnLayerDevice.Matches;
        // Every keyboard packet must consume its exact hook observation. If
        // non-target keyboards left observations behind, an identical target
        // edge could falsely make a missing hook appear healthy.
        if (header.Type != RawInputTypeKeyboard && !targetDevice)
        {
            return;
        }

        uint size = header.Size;
        nint buffer = EnsureRawInputBuffer(size);
        uint receivedSize = size;
        uint result = GetRawInputData(
            rawInputHandle,
            RawInputCommand,
            buffer,
            ref receivedSize,
            headerSize);
        if (result == uint.MaxValue)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }
        if (result < headerSize || receivedSize < headerSize)
        {
            InvalidateBlade18Packet();
            return;
        }

        RawInputHeader receivedHeader = Marshal.PtrToStructure<RawInputHeader>(buffer);
        if (receivedHeader.Size < headerSize
            || receivedHeader.Size > receivedSize
            || receivedHeader.Device != header.Device)
        {
            InvalidateBlade18Packet();
            return;
        }

        if (receivedHeader.Type == RawInputTypeKeyboard)
        {
            // SendInput packets carry no device; only real keyboard input is reported.
            if (observeKeyboardInput is not null && receivedHeader.Device != 0
                && receivedSize >= headerSize + Marshal.SizeOf<RawKeyboard>())
            {
                RawKeyboard observed = Marshal.PtrToStructure<RawKeyboard>(
                    nint.Add(buffer, checked((int)headerSize)));
                try
                {
                    observeKeyboardInput(observed.MakeCode, observed.Flags);
                }
                catch (Exception exception) when (exception is not OutOfMemoryException)
                {
                    // An observer failure must not change Fn or keyboard handling here.
                    // The delivery check then sees no packet and fails closed.
                    Trace.TraceWarning("Keyboard input observer failed: {0}", exception.GetType().Name);
                }
            }
            ProcessKeyboard(buffer, headerSize, receivedSize, deviceKind, fnLayerDevice, messageTime);
        }
        else if (receivedHeader.Type == RawInputTypeHid && targetDevice)
        {
            ProcessHid(buffer, headerSize, receivedSize, deviceKind, fnLayerDevice, receivedHeader.Device);
        }
    }

    private nint EnsureRawInputBuffer(uint size)
    {
        int requested = checked((int)size);
        if (rawInputBufferCapacity >= requested)
        {
            return rawInputBuffer;
        }

        rawInputBuffer = rawInputBuffer == 0
            ? Marshal.AllocHGlobal(requested)
            : Marshal.ReAllocHGlobal(rawInputBuffer, requested);
        rawInputBufferCapacity = requested;
        return rawInputBuffer;
    }

    private void ReleaseRawInputBuffer()
    {
        nint buffer = Interlocked.Exchange(ref rawInputBuffer, 0);
        rawInputBufferCapacity = 0;
        if (buffer != 0)
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    private void ProcessKeyboard(
        nint buffer,
        uint headerSize,
        uint receivedSize,
        RazerBladeInputDeviceKind deviceKind,
        SynapseFnLayerDevice fnLayerDevice,
        uint messageTime)
    {
        int keyboardSize = Marshal.SizeOf<RawKeyboard>();
        if (receivedSize < headerSize + keyboardSize)
        {
            if (fnLayerDevice.Matches)
            {
                InvalidateBlade18Packet();
            }
            return;
        }

        RawKeyboard keyboard = Marshal.PtrToStructure<RawKeyboard>(
            nint.Add(buffer, checked((int)headerSize)));
        bool keyDown = (keyboard.Flags & RawKeyboardBreakFlag) == 0;

        bool observedByHook = hookHealth.Consume(
            keyboard.MakeCode,
            keyDown,
            messageTime);
        bool extended = (keyboard.Flags & 0x02) != 0;
        bool blade18Admitted = ReadBlade18Admission();
        // Suppressed hook edges produce no packet here; the hook routes them.
        if (!observedByHook
            && fnLayerDevice.Matches
            && ReconcileBlade18PassedThroughEdge(
                blade18Keyboard, keyboard.MakeCode, extended, keyDown, readFunctionRowBackend(),
                out Blade18DefaultFnInputEvent? release, out bool reinstallBlade18Hook))
        {
            if (blade18Admitted && release is { } released)
            {
                ConfirmBlade18Input(released, extended);
            }
            if (keyDown && blade18ConfirmedPresses.Remove((keyboard.MakeCode, extended)))
            {
                resetFunctionRowInput();
            }
            if (reinstallBlade18Hook)
            {
                ReinstallKeyboardHook();
            }
        }
        // Check the packet's keyboard and admission before taking the hook's
        // pass-through decision, so another keyboard's packet with the same
        // scan code cannot use it up.
        if (keyDown
            && fnLayerDevice.Profile is not null
            && blade18Admitted
            && blade18Fn.FunctionHeld
            && blade18Keyboard.TryTakeFreshPassThrough(
                keyboard.MakeCode, extended, out Blade18DefaultFnAction passedAction)
            && TryCreatePassThroughFnShortcut(
                passedAction,
                fnLayerDevice,
                blade18Admitted,
                blade18Fn.FunctionHeld,
                out Blade18FnShortcut passedShortcut))
        {
            PublishPassThroughFnShortcut(passedShortcut);
        }
        Volatile.Write(ref blade18FunctionRowHeld, blade18Keyboard.HasActiveFunctionRowKeys ? 1 : 0);
        FunctionRowHookRecoveryResult recovery =
            readFunctionRowBackend() != KeyboardInputBackend.WindowsHook && !functionRowInput.HasActiveKeys
                ? default
                : FunctionRowHookRecovery.EvaluateTargetPacket(
                functionRowInput,
                deviceKind,
                observedByHook,
                keyboard.MakeCode,
                keyDown);
        Volatile.Write(ref windowsFunctionRowHeld, functionRowInput.HasActiveKeys ? 1 : 0);
        if (recovery.ReinstallHook)
        {
            if (recovery.ReleaseEvent is { } inputEvent)
            {
                publishFunctionRowInput(inputEvent);
            }

            ReinstallKeyboardHook();
        }
        if (SpecialKeyRawKeyboardState.TryCreateTrigger(
                deviceKind,
                keyboard.VirtualKey,
                keyDown,
                performanceFunctionKeyPressed,
                specialKeyPressed,
                out SpecialKeySlot specialKey)
            && readSpecialKeyInputAdmitted(specialKey)
            && ShouldOverrideSpecialKey(
                deviceKind,
                specialKey,
                shouldOverrideSpecialKey(specialKey)))
        {
            publishSpecialKey(specialKey);
        }
        // A pulse carries no model tag. Do not send another known laptop's
        // slot numbers into the currently verified model's renderer.
        if (deviceKind != readVerifiedInputDeviceKind())
        {
            return;
        }
        if (!ReactiveRawKeyboardInput.TryCreatePulses(
            deviceKind,
            readBlade18KeyboardLayoutId(),
            readBlade14KeyboardEdition(),
            keyboard.MakeCode,
            keyboard.Flags,
            out ReactiveKeyPulse primary,
            out ReactiveKeyPulse? secondary))
        {
            return;
        }

        long observedTimestamp = Stopwatch.GetTimestamp();
        publish(WithObservedTimestamp(primary, observedTimestamp));
        if (secondary is { } secondPulse)
        {
            publish(WithObservedTimestamp(secondPulse, observedTimestamp));
        }
    }

    private void ProcessHid(
        nint buffer,
        uint headerSize,
        uint receivedSize,
        RazerBladeInputDeviceKind deviceKind,
        SynapseFnLayerDevice fnLayerDevice,
        nint collection)
    {
        // Malformed target packets cancel held shortcuts before any action.
        // Route by keyboard identity, not only by verified status: before the
        // model is verified, a profiled keyboard's report 4 is dropped here
        // instead of reaching another model's special-key decoders below.
        bool blade18 = fnLayerDevice.OwnsRazerKeyReport;
        bool blade18Admitted = ReadBlade18Admission();
        bool boundBlade18Collection = blade18 && blade18Fn.IsBoundCollection(collection);
        const int rawHidHeaderSize = sizeof(uint) * 2;
        if (receivedSize < headerSize + rawHidHeaderSize)
        {
            if (boundBlade18Collection)
            {
                blade18Fn.Invalidate();
                CancelBlade18Input();
            }
            return;
        }

        nint hid = nint.Add(buffer, checked((int)headerSize));
        uint reportSize = unchecked((uint)Marshal.ReadInt32(hid));
        uint reportCount = unchecked((uint)Marshal.ReadInt32(hid, sizeof(uint)));
        if (reportSize == 0 || reportCount == 0)
        {
            if (boundBlade18Collection)
            {
                blade18Fn.Invalidate();
                CancelBlade18Input();
            }
            return;
        }

        ulong rawBytes = (ulong)reportSize * reportCount;
        ulong requiredBytes = (ulong)headerSize + rawHidHeaderSize + rawBytes;
        if (rawBytes > MaximumRawInputBytes || requiredBytes > receivedSize)
        {
            if (boundBlade18Collection)
            {
                blade18Fn.Invalidate();
                CancelBlade18Input();
            }
            return;
        }

        nint reports = nint.Add(hid, rawHidHeaderSize);
        if (fnLayerDevice.Profile is { } profile
            && !profile.AcceptsReportLength(checked((int)Math.Min(reportSize, int.MaxValue))))
        {
            if (boundBlade18Collection)
            {
                blade18Fn.Invalidate();
                CancelBlade18Input();
            }
            if (!fnLayerDevice.SharesReportWithModelDecoders)
            {
                return;
            }
            blade18 = false;
        }
        // Copy the whole Razer-key snapshot: Synapse scans every slot.
        Span<byte> report = stackalloc byte[SynapseRazerKeyReport.MaximumLength];
        report.Clear();
        int inspectedBytes = (int)Math.Min((uint)report.Length, reportSize);
        for (uint index = 0; index < reportCount; index++)
        {
            nint reportAddress = nint.Add(
                reports,
                checked((int)(index * reportSize)));
            for (int offset = 0; offset < inspectedBytes; offset++)
            {
                report[offset] = Marshal.ReadByte(reportAddress, offset);
            }
            if (blade18)
            {
                // A profiled model's keyboard: its report 4 belongs to the
                // shared default Fn layer, never to another model's
                // special-key or performance decoder below. Driver-mode
                // models also feed the same report to their own decoders.
                ObserveBlade18FnReport(
                    blade18Fn,
                    fnLayerDevice,
                    collection,
                    report[..inspectedBytes],
                    blade18Admitted,
                    reportBlade18FnDiagnostic);
                if (blade18Fn.IsAmbiguous)
                {
                    CancelBlade18Input();
                }
                if (!fnLayerDevice.SharesReportWithModelDecoders)
                {
                    continue;
                }
            }
            bool specialTriggered = RazerBladeSpecialKeyRawHidInput.TryCreateTrigger(
                deviceKind,
                report[..inspectedBytes],
                ref performanceFunctionKeyPressed,
                specialKeyPressed,
                out SpecialKeySlot specialKey);
            functionKeyObservation.Observe(deviceKind, report[..inspectedBytes]);
            bool inputAdmitted = specialTriggered
                && readSpecialKeyInputAdmitted(specialKey);
            bool overrideSpecialKey = inputAdmitted
                && specialTriggered
                && ShouldOverrideSpecialKey(
                    deviceKind,
                    specialKey,
                    shouldOverrideSpecialKey(specialKey));
            if (overrideSpecialKey)
            {
                publishSpecialKey(specialKey);
            }
            if (specialTriggered
                && specialKey == SpecialKeySlot.M4
                && overrideSpecialKey)
            {
                continue;
            }
            if (deviceKind == RazerBladeInputDeviceKind.Rz09_0528)
            {
                // PID 02C6's M4 packet must not reach the 02E0 decoders.
                continue;
            }
            if (Rz09_0581DefaultLaptopKeyRawHidInput.TryCreateTrigger(
                report[..inspectedBytes],
                ref defaultGamingModePressed,
                ref defaultMicrophoneMutePressed,
                out SpecialKeySlot defaultLaptopKey))
            {
                publishDefaultLaptopKey(defaultLaptopKey);
            }
            if (Rz09_0581PerformanceShortcutRawHidInput.TryCreateTrigger(
                report[..inspectedBytes],
                ref performanceFunctionKeyPressed,
                ref dedicatedPerformanceButtonPressed,
                out PerformanceShortcutSource shortcut))
            {
                publishPerformanceShortcut(shortcut);
            }
            // Fn-layer highlighting is composed by the keyboard firmware. The
            // PID 02E0 capture shows no changed host matrix frame on Fn make;
            // converting it to a single-slot Reactive pulse instead replaces
            // the firmware overlay with an incorrect host-rendered frame.
        }
    }

    internal static bool ShouldOverrideSpecialKey(
        RazerBladeInputDeviceKind deviceKind,
        SpecialKeySlot specialKey,
        bool configuredOverride) =>
        configuredOverride
        || deviceKind == RazerBladeInputDeviceKind.Rz09_0528
        && specialKey == SpecialKeySlot.M4;

    private void ReinstallKeyboardHook()
    {
        if (observeOnly)
        {
            return;
        }
        try
        {
            if (messageThreadFailure is not null || !keyboardHooks.InstallOrReplace())
            {
                throw new InvalidOperationException(
                    "The previous function-row keyboard hook could not be retired.");
            }
        }
        catch (Exception exception)
        {
            // This runs inside WndProc, whose packet boundary catches exceptions.
            // Stop the owning thread explicitly, then publish its fault after all
            // retained handles have had their final cleanup attempt.
            messageThreadFailure ??= exception;
            PostQuitMessage(0);
            throw;
        }
        hookHealth.Clear();
        Trace.TraceWarning(
            "OpenBlade restored a missing function-row keyboard hook from target-device Raw Input.");
    }

    private static nint CreateKeyboardHook()
    {
        nint hook = SetWindowsHookEx(
            LowLevelKeyboardHook, KeyboardProcedureCallback, GetModuleHandle(null), 0);
        return hook != 0 ? hook : throw new Win32Exception(
            Marshal.GetLastWin32Error(), "Unable to observe shared Fn-layer keys.");
    }

    private static bool ReleaseKeyboardHook(nint hook)
    {
        if (UnhookWindowsHookEx(hook))
        {
            return true;
        }
        Trace.TraceWarning("Special-key keyboard hook cleanup failed: {0}",
            Marshal.GetLastWin32Error());
        return false;
    }

    private static ReactiveKeyPulse WithObservedTimestamp(
        ReactiveKeyPulse pulse,
        long observedTimestamp) =>
        new(pulse.MatrixSlot, observedTimestamp);

    private bool TryGetInputIdentity(
        nint deviceHandle,
        out InputDeviceIdentity identity)
    {
        if (inputDevices.TryGetValue(deviceHandle, out identity))
        {
            return true;
        }

        if (TryResolveInputIdentity(deviceHandle) is not { } resolved)
        {
            // A failed identity query is not evidence that the device is
            // unsupported. Retry on its next packet instead of permanently
            // caching a transient setup/resume failure.
            identity = InputDeviceIdentity.Unknown;
            return false;
        }

        inputDevices.TryAdd(deviceHandle, resolved);
        identity = resolved;
        return true;
    }

    private static RazerBladeInputDeviceKind? TryResolveInputDevice(nint deviceHandle) =>
        TryResolveInputIdentity(deviceHandle)?.Kind;

    private static InputDeviceIdentity? TryResolveInputIdentity(nint deviceHandle)
    {
        if (deviceHandle == 0)
        {
            return InputDeviceIdentity.Unknown;
        }

        string? name = TryReadInputDeviceName(deviceHandle, out bool oversized);
        return oversized
            ? InputDeviceIdentity.Unknown
            : name is null ? null : InputDeviceIdentity.FromPath(name);
    }

    /// <summary>Reads the device's Raw Input interface path, or null on failure.</summary>
    private static string? TryReadInputDeviceName(nint deviceHandle) =>
        deviceHandle == 0 ? null : TryReadInputDeviceName(deviceHandle, out _);

    private static string? TryReadInputDeviceName(nint deviceHandle, out bool oversized)
    {
        oversized = false;
        uint characterCount = 0;
        uint sizingResult = GetRawInputDeviceInfo(
            deviceHandle,
            RawInputDeviceName,
            null,
            ref characterCount);
        if (sizingResult == uint.MaxValue || characterCount == 0)
        {
            return null;
        }
        if (characterCount > 4096)
        {
            oversized = true;
            return null;
        }

        var name = new StringBuilder(checked((int)characterCount));
        uint result = GetRawInputDeviceInfo(
            deviceHandle,
            RawInputDeviceName,
            name,
            ref characterCount);
        return result == uint.MaxValue ? null : name.ToString();
    }

    /// <param name="Kind">The model-specific lighting and input classification.</param>
    /// <param name="RazerProductId">The exact Razer USB product, for any collection.</param>
    internal readonly record struct InputDeviceIdentity(
        RazerBladeInputDeviceKind Kind,
        string? RazerProductId)
    {
        public static InputDeviceIdentity Unknown => new(RazerBladeInputDeviceKind.Unsupported, null);

        public static InputDeviceIdentity FromPath(string path) => new(
            RazerBladeReactiveInputDevice.ClassifyPath(path),
            SynapseDefaultFnLayerCatalog.TryReadRazerProductId(path, out string productId)
                ? productId
                : null);

        public bool IsDefaultFnLayerDevice(SynapseDefaultFnLayerProfile? profile) =>
            profile is not null
            && string.Equals(RazerProductId, profile.UsbProductId, StringComparison.OrdinalIgnoreCase);
    }

    private static void RegisterRawInput(nint target, uint flags)
    {
        RawInputDevice[] devices =
        [
            new()
            {
                UsagePage = GenericDesktopUsagePage,
                Usage = PageOnlyUsage,
                Flags = flags | RawInputDevicePageOnly,
                Target = target,
            },
            new()
            {
                UsagePage = ConsumerUsagePage,
                Usage = PageOnlyUsage,
                Flags = flags | RawInputDevicePageOnly,
                Target = target,
            },
        ];
        if (!RegisterRawInputDevices(
            devices,
            checked((uint)devices.Length),
            checked((uint)Marshal.SizeOf<RawInputDevice>())))
        {
            throw new Win32Exception(
                Marshal.GetLastWin32Error(),
                "Unable to register keyboard input for Reactive lighting.");
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RawInputDevice
    {
        internal ushort UsagePage;
        internal ushort Usage;
        internal uint Flags;
        internal nint Target;
    }

    internal delegate uint RawInputDeviceListReader(
        RawInputDeviceListEntry[]? devices, ref uint count, uint structureSize);

    [StructLayout(LayoutKind.Sequential)]
    internal struct RawInputDeviceListEntry
    {
        internal nint Device;
        internal uint Type;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RawInputHeader
    {
        internal uint Type;
        internal uint Size;
        internal nint Device;
        internal nuint WindowParameter;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RawKeyboard
    {
        internal ushort MakeCode;
        internal ushort Flags;
        internal ushort Reserved;
        internal ushort VirtualKey;
        internal uint Message;
        internal uint ExtraInformation;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct LowLevelKeyboardInput
    {
        internal uint VirtualKey;
        internal uint ScanCode;
        internal uint Flags;
        internal uint Time;
        internal nuint ExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WindowClass
    {
        internal uint Size;
        internal uint Style;
        internal WindowProcedure Procedure;
        internal int ClassExtraBytes;
        internal int WindowExtraBytes;
        internal nint Instance;
        internal nint Icon;
        internal nint Cursor;
        internal nint BackgroundBrush;
        internal string? MenuName;
        internal string ClassName;
        internal nint SmallIcon;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct WindowMessage
    {
        internal nint Window;
        internal uint Message;
        internal nuint WindowParameter;
        internal nint MessageParameter;
        internal uint Time;
        internal Point Point;
        internal uint Private;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Point
    {
        internal int X;
        internal int Y;
    }

    private delegate nint WindowProcedure(
        nint window,
        uint message,
        nuint windowParameter,
        nint messageParameter);

    private delegate nint LowLevelKeyboardProcedure(
        int code,
        nuint windowParameter,
        nint messageParameter);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern nint GetModuleHandle(string? moduleName);

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern ushort RegisterClassEx(ref WindowClass windowClass);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool UnregisterClass(string className, nint instance);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern nint CreateWindowEx(
        uint extendedStyle,
        string className,
        string windowName,
        uint style,
        int x,
        int y,
        int width,
        int height,
        nint parent,
        nint menu,
        nint instance,
        nint parameter);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool DestroyWindow(nint window);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool PostMessage(
        nint window,
        uint message,
        nuint windowParameter,
        nint messageParameter);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool PostThreadMessage(
        uint threadId,
        uint message,
        nuint windowParameter,
        nint messageParameter);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern int GetMessage(
        out WindowMessage message,
        nint window,
        uint minimumMessage,
        uint maximumMessage);

    [DllImport("user32.dll")]
    private static extern bool TranslateMessage(ref WindowMessage message);

    [DllImport("user32.dll")]
    private static extern int GetMessageTime();

    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int virtualKey);

    [DllImport("user32.dll")]
    private static extern nint DispatchMessage(ref WindowMessage message);

    [DllImport("user32.dll")]
    private static extern void PostQuitMessage(int exitCode);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern nint SetWindowsHookEx(
        int hookId,
        LowLevelKeyboardProcedure procedure,
        nint module,
        uint threadId);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnhookWindowsHookEx(nint hook);

    [DllImport("user32.dll")]
    private static extern nint CallNextHookEx(
        nint hook,
        int code,
        nuint windowParameter,
        nint messageParameter);

    [DllImport("user32.dll")]
    private static extern nint DefWindowProc(
        nint window,
        uint message,
        nuint windowParameter,
        nint messageParameter);

    [DllImport("user32.dll")]
    private static extern uint GetQueueStatus(uint flags);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool RegisterRawInputDevices(
        [In] RawInputDevice[] rawInputDevices,
        uint deviceCount,
        uint structureSize);

    [DllImport("wtsapi32.dll", EntryPoint = "WTSQuerySessionInformationW", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WTSQuerySessionInformation(
        nint server, int sessionId, int informationClass, out nint buffer, out uint bytes);

    [DllImport("wtsapi32.dll")]
    private static extern void WTSFreeMemory(nint buffer);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint GetRawInputDeviceList(
        [Out] RawInputDeviceListEntry[]? devices, ref uint count, uint structureSize);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint GetRawInputData(
        nint rawInputHandle,
        uint command,
        nint data,
        ref uint size,
        uint headerSize);

    [DllImport(
        "user32.dll",
        EntryPoint = "GetRawInputData",
        SetLastError = true)]
    private static extern uint GetRawInputHeader(
        nint rawInputHandle,
        uint command,
        ref RawInputHeader data,
        ref uint size,
        uint headerSize);

    [DllImport(
        "user32.dll",
        EntryPoint = "GetRawInputDeviceInfoW",
        CharSet = CharSet.Unicode,
        SetLastError = true)]
    private static extern uint GetRawInputDeviceInfo(
        nint device,
        uint command,
        StringBuilder? data,
        ref uint size);
}
