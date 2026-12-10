using System.ComponentModel;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal readonly record struct NativeCallResult(bool Succeeded, int ErrorCode);

internal sealed class NativeCompletionContext
{
    private readonly Action<NativeIoCompletion> callback;
    private readonly MailboxLifetime.Participation? lifetime;
    private int completed;

    internal NativeCompletionContext(Action<NativeIoCompletion> callback, MailboxLifetime.Participation? lifetime = null)
    {
        ArgumentNullException.ThrowIfNull(callback);
        this.callback = callback;
        this.lifetime = lifetime;
    }

    internal void Complete(uint errorCode, uint bytesTransferred)
    {
        if (Interlocked.Exchange(ref completed, 1) == 0)
        {
            using var participation = lifetime?.Child();
            try
            {
                callback(new NativeIoCompletion(
                    errorCode == 0,
                    unchecked((int)bytesTransferred),
                    unchecked((int)errorCode)));
            }
            catch (Exception error) { participation?.Fail(error); throw; }
        }
    }
}

internal interface IWindowsHidKernel
{
    IntPtr AllocateNativeOverlapped(
        ThreadPoolBoundHandle boundHandle,
        NativeCompletionContext completionContext,
        byte[] pinData);

    void FreeNativeOverlapped(ThreadPoolBoundHandle boundHandle, IntPtr overlapped);

    NativeCallResult DeviceIoControl(
        SafeFileHandle fileHandle,
        uint controlCode,
        IntPtr input,
        uint inputLength,
        IntPtr output,
        uint outputLength,
        IntPtr overlapped);

    NativeCallResult CancelIoEx(SafeFileHandle fileHandle, IntPtr overlapped);
}

internal sealed partial class WindowsHidNative : IHidCandidateNative, IOverlappedFeatureNative, IHidDescriptorNative
{
    private const uint IoctlHidSetFeature = 0x000B0191;
    private const uint IoctlHidGetFeature = 0x000B0192;
    private const int ErrorIoPending = 997;
    private const int ErrorNotFound = 1168;
    private const int ErrorInvalidParameter = 87;
    private const int ErrorInsufficientBuffer = 122;
    private const int ErrorNoMoreItems = 259;
    private const uint Present = 0x00000002;
    private const uint DeviceInterface = 0x00000010;
    private const int HidPInput = 0;
    private const int HidPStatusSuccess = 0x00110000;
    private readonly IWindowsHidKernel kernel;
    private readonly MailboxLifetime? lifetime;
    private readonly Func<string, HidOpenParameters, SafeFileHandle>? openForTests;

    internal WindowsHidNative(MailboxLifetime? lifetime) : this(WindowsHidKernel.Instance) { this.lifetime = lifetime; }

    internal WindowsHidNative(MailboxLifetime lifetime, Func<string, HidOpenParameters, SafeFileHandle> openForTests)
        : this(lifetime)
    { this.openForTests = openForTests; }

    internal WindowsHidNative()
        : this(WindowsHidKernel.Instance)
    {
    }

    internal WindowsHidNative(IWindowsHidKernel kernel)
    {
        ArgumentNullException.ThrowIfNull(kernel);
        this.kernel = kernel;
    }

    public IReadOnlyList<string> EnumerateDevicePaths()
    {
        HidD_GetHidGuid(out Guid hidGuid);
        IntPtr deviceSet = SetupDiGetClassDevs(
            ref hidGuid,
            null,
            IntPtr.Zero,
            Present | DeviceInterface);
        if (deviceSet == new IntPtr(-1))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        try
        {
            List<string> paths = [];
            uint index = 0;
            while (TryGetDevicePath(deviceSet, ref hidGuid, index++, out string? path))
            {
                paths.Add(path);
            }

            return paths;
        }
        finally
        {
            _ = SetupDiDestroyDeviceInfoList(deviceSet);
        }
    }

    public unsafe HidCandidateOpenResult TryOpen(
        string path,
        HidOpenParameters parameters)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(path);
        SecurityAttributes securityAttributes = new()
        {
            Length = Marshal.SizeOf<SecurityAttributes>(),
            InheritHandle = parameters.Inheritable,
        };
        IntPtr security = parameters.Inheritable
            ? (IntPtr)(&securityAttributes)
            : IntPtr.Zero;
        var participation = lifetime?.Reserve();
        try
        {
            SafeFileHandle fileHandle = openForTests is not null ? openForTests(path, parameters) : CreateFile(
                path,
                parameters.DesiredAccess,
                parameters.ShareMode,
                security,
                parameters.CreationDisposition,
                parameters.FlagsAndAttributes,
                IntPtr.Zero);
            if (fileHandle.IsInvalid)
            {
                int error = Marshal.GetLastWin32Error();
                fileHandle.Dispose();
                participation?.Dispose();
                return new(null, error);
            }

            return new(new OpenedCandidateHandle(fileHandle) { Lifetime = participation }, null);
        }
        catch (Exception error) { participation?.Fail(error); participation?.Dispose(); throw; }
    }

    public HidHandleIdentity ReadIdentity(OpenedCandidateHandle handle)
    {
        ArgumentNullException.ThrowIfNull(handle);
        HidAttributes attributes = new() { Size = Marshal.SizeOf<HidAttributes>() };
        if (!HidD_GetAttributes(handle.FileHandle, ref attributes))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        if (!HidD_GetPreparsedData(handle.FileHandle, out IntPtr preparsedData))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        try
        {
            HidCaps caps = default;
            int status = HidP_GetCaps(preparsedData, ref caps);
            if (status < 0)
            {
                throw new InvalidOperationException(
                    $"HidP_GetCaps failed with NTSTATUS 0x{unchecked((uint)status):X8}.");
            }

            return new HidHandleIdentity(
                attributes.VendorId,
                attributes.ProductId,
                caps.UsagePage,
                caps.Usage,
                caps.FeatureReportByteLength,
                attributes.VersionNumber);
        }
        finally
        {
            _ = HidD_FreePreparsedData(preparsedData);
        }
    }

    public unsafe HidDescriptorRead ReadDescriptor(OpenedCandidateHandle handle)
    {
        ArgumentNullException.ThrowIfNull(handle);
        HidAttributes attributes = new() { Size = Marshal.SizeOf<HidAttributes>() };
        if (!HidD_GetAttributes(handle.FileHandle, ref attributes))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        if (!HidD_GetPreparsedData(handle.FileHandle, out IntPtr preparsedData))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        try
        {
            HidCaps caps = default;
            int status = HidP_GetCaps(preparsedData, ref caps);
            if (status != HidPStatusSuccess)
            {
                throw new HidDescriptorParseException(nameof(HidP_GetCaps), status);
            }

            (byte[] buttonBuffer, int buttonCount) = ReadInputCaps(
                preparsedData,
                caps.NumberInputButtonCaps,
                buttons: true);
            (byte[] valueBuffer, int valueCount) = ReadInputCaps(
                preparsedData,
                caps.NumberInputValueCaps,
                buttons: false);
            return new HidDescriptorRead(
                attributes.VendorId,
                attributes.ProductId,
                caps.UsagePage,
                caps.Usage,
                caps.InputReportByteLength,
                caps.OutputReportByteLength,
                caps.FeatureReportByteLength,
                buttonCount,
                HidDescriptorCapsParser.ParseButtonCaps(
                    buttonBuffer,
                    buttonCount,
                    HidDescriptorDiagnosticsCollector.MaximumCapsPerKind),
                valueCount,
                HidDescriptorCapsParser.ParseValueCaps(
                    valueBuffer,
                    valueCount,
                    HidDescriptorDiagnosticsCollector.MaximumCapsPerKind));
        }
        finally
        {
            _ = HidD_FreePreparsedData(preparsedData);
        }
    }

    private static unsafe (byte[] Buffer, int Count) ReadInputCaps(
        IntPtr preparsedData,
        ushort expectedCount,
        bool buttons)
    {
        if (expectedCount == 0)
        {
            return ([], 0);
        }

        byte[] buffer = new byte[expectedCount * HidDescriptorCapsParser.CapsStructureSize];
        ushort length = expectedCount;
        int status;
        fixed (byte* pointer = buffer)
        {
            status = buttons
                ? HidP_GetButtonCaps(HidPInput, pointer, ref length, preparsedData)
                : HidP_GetValueCaps(HidPInput, pointer, ref length, preparsedData);
        }

        if (status != HidPStatusSuccess)
        {
            throw new HidDescriptorParseException(
                buttons ? nameof(HidP_GetButtonCaps) : nameof(HidP_GetValueCaps),
                status);
        }

        return (buffer, Math.Min(length, expectedCount));
    }

    public OpenedHidHandle BindSelected(OpenedCandidateHandle handle)
    {
        ArgumentNullException.ThrowIfNull(handle);
        ThreadPoolBoundHandle boundHandle = ThreadPoolBoundHandle.BindHandle(handle.FileHandle);
        SafeFileHandle? transferredFileHandle = null;
        try
        {
            transferredFileHandle = handle.TransferOwnership();
            OpenedHidHandle opened = new(transferredFileHandle, boundHandle) { Lifetime = handle.Lifetime };
            transferredFileHandle = null;
            return opened;
        }
        catch (Exception error)
        {
            handle.Lifetime?.Fail(error);
            handle.Lifetime?.Dispose();
            boundHandle.Dispose();
            transferredFileHandle?.Dispose();
            throw;
        }
    }

    public NativeSubmissionResult Submit(
        OpenedHidHandle handle,
        uint controlCode,
        byte[] buffer,
        NativeOperationToken operation,
        Action<NativeIoCompletion> completionCallback)
    {
        bool isSet = controlCode == IoctlHidSetFeature;
        bool isGet = controlCode == IoctlHidGetFeature;
        bool supportedLength = buffer is not null &&
            (buffer.Length == RazerReport.ReportLength + 1 ||
                (isSet && buffer.Length == TargetBladeDevice.MatrixFeatureReportByteLength));
        if (handle is null ||
            buffer is null ||
            operation is null ||
            completionCallback is null ||
            !supportedLength ||
            !ReferenceEquals(buffer, operation.PinnedBuffer) ||
            (!isSet && !isGet))
        {
            return new NativeSubmissionResult(
                NativeSubmissionKind.ImmediateFailure,
                ErrorInvalidParameter);
        }

        IntPtr overlapped = IntPtr.Zero;
        bool attached = false;
        try
        {
            var completionContext = new NativeCompletionContext(completionCallback, operation.Lifetime);
            overlapped = kernel.AllocateNativeOverlapped(
                handle.BoundHandle,
                completionContext,
                operation.PinnedBuffer);
            operation.Attach(handle.BoundHandle, kernel, overlapped);
            attached = true;
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(nameof(WindowsHidNative), nameof(Submit), exception,
                "Native-overlapped preparation failed.");
            if (!attached && overlapped != IntPtr.Zero)
            {
                try
                {
                    kernel.FreeNativeOverlapped(handle.BoundHandle, overlapped);
                }
                catch (Exception cleanupException)
                {
                    operation.Lifetime?.Fail(cleanupException);
                    DiagnosticTrace.TraceException(nameof(WindowsHidNative), nameof(Submit), cleanupException,
                        "Native-overlapped cleanup failed after preparation failure.");
                }
            }

            return ManagedSubmissionFailure(exception);
        }

        IntPtr bufferPointer;
        try
        {
            bufferPointer = operation.PinnedAddress;
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(nameof(WindowsHidNative), nameof(Submit), exception,
                "Pinned-buffer address acquisition failed.");
            return ManagedSubmissionFailure(exception);
        }

        NativeCallResult nativeResult;
        try
        {
            uint bufferLength = checked((uint)buffer.Length);
            nativeResult = isSet
                ? kernel.DeviceIoControl(
                    handle.FileHandle,
                    controlCode,
                    bufferPointer,
                    bufferLength,
                    IntPtr.Zero,
                    0,
                    operation.GetNativeOverlapped())
                : kernel.DeviceIoControl(
                    handle.FileHandle,
                    controlCode,
                    IntPtr.Zero,
                    0,
                    bufferPointer,
                    bufferLength,
                    operation.GetNativeOverlapped());
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(nameof(WindowsHidNative), nameof(Submit), exception,
                "DeviceIoControl submission failed before a native completion was available.");
            return ManagedSubmissionFailure(exception);
        }

        if (nativeResult.Succeeded)
        {
            return new NativeSubmissionResult(NativeSubmissionKind.Submitted, 0);
        }

        return nativeResult.ErrorCode == ErrorIoPending
            ? new NativeSubmissionResult(NativeSubmissionKind.Pending, ErrorIoPending)
            : new NativeSubmissionResult(
                NativeSubmissionKind.ImmediateFailure,
                nativeResult.ErrorCode);
    }

    public NativeCancelResult Cancel(
        OpenedHidHandle handle,
        NativeOperationToken operation)
    {
        if (handle is null || operation is null)
        {
            return NativeCancelResult.Failed;
        }

        try
        {
            NativeCallResult result = kernel.CancelIoEx(
                handle.FileHandle,
                operation.GetNativeOverlapped());
            if (result.Succeeded)
            {
                return NativeCancelResult.Requested;
            }

            return result.ErrorCode == ErrorNotFound
                ? NativeCancelResult.NotFound
                : NativeCancelResult.Failed;
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(nameof(WindowsHidNative), nameof(Cancel), exception);
            return NativeCancelResult.Failed;
        }
    }

    private static NativeSubmissionResult ManagedSubmissionFailure(Exception exception) =>
        new(NativeSubmissionKind.ImmediateFailure, exception.HResult);

    private static bool TryGetDevicePath(
        IntPtr deviceSet,
        ref Guid hidGuid,
        uint index,
        [NotNullWhen(true)] out string? devicePath)
    {
        DeviceInterfaceData interfaceData = new()
        {
            Size = Marshal.SizeOf<DeviceInterfaceData>(),
        };
        if (!SetupDiEnumDeviceInterfaces(
            deviceSet,
            IntPtr.Zero,
            ref hidGuid,
            index,
            ref interfaceData))
        {
            int error = Marshal.GetLastWin32Error();
            devicePath = null;
            if (error == ErrorNoMoreItems)
            {
                return false;
            }

            throw new Win32Exception(error);
        }

        bool sizeRead = SetupDiGetDeviceInterfaceDetail(
            deviceSet,
            ref interfaceData,
            IntPtr.Zero,
            0,
            out uint requiredSize,
            IntPtr.Zero);
        int sizeError = Marshal.GetLastWin32Error();
        uint minimumSize = checked((uint)(IntPtr.Size == 8 ? 8 : 6));
        if (sizeRead
            || sizeError != ErrorInsufficientBuffer
            || requiredSize < minimumSize
            || requiredSize > int.MaxValue)
        {
            throw new Win32Exception(
                sizeError == 0 ? ErrorInvalidParameter : sizeError);
        }

        IntPtr detail = Marshal.AllocHGlobal(checked((int)requiredSize));
        try
        {
            Marshal.WriteInt32(detail, IntPtr.Size == 8 ? 8 : 6);
            if (!SetupDiGetDeviceInterfaceDetail(
                deviceSet,
                ref interfaceData,
                detail,
                requiredSize,
                out _,
                IntPtr.Zero))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error());
            }

            devicePath = Marshal.PtrToStringUni(IntPtr.Add(detail, 4));
            return !string.IsNullOrWhiteSpace(devicePath);
        }
        finally
        {
            Marshal.FreeHGlobal(detail);
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SecurityAttributes
    {
        public int Length;
        public IntPtr SecurityDescriptor;
        [MarshalAs(UnmanagedType.Bool)]
        public bool InheritHandle;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct DeviceInterfaceData
    {
        public int Size;
        public Guid InterfaceClassGuid;
        public int Flags;
        public UIntPtr Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HidAttributes
    {
        public int Size;
        public ushort VendorId;
        public ushort ProductId;
        public ushort VersionNumber;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct HidCaps
    {
        public ushort Usage;
        public ushort UsagePage;
        public ushort InputReportByteLength;
        public ushort OutputReportByteLength;
        public ushort FeatureReportByteLength;
        public fixed ushort Reserved[17];
        public ushort NumberLinkCollectionNodes;
        public ushort NumberInputButtonCaps;
        public ushort NumberInputValueCaps;
        public ushort NumberInputDataIndices;
        public ushort NumberOutputButtonCaps;
        public ushort NumberOutputValueCaps;
        public ushort NumberOutputDataIndices;
        public ushort NumberFeatureButtonCaps;
        public ushort NumberFeatureValueCaps;
        public ushort NumberFeatureDataIndices;
    }

    [LibraryImport("hid.dll")]
    private static partial void HidD_GetHidGuid(out Guid hidGuid);

    [LibraryImport("hid.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool HidD_GetAttributes(
        SafeFileHandle device,
        ref HidAttributes attributes);

    [LibraryImport("hid.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool HidD_GetPreparsedData(
        SafeFileHandle device,
        out IntPtr preparsedData);

    [LibraryImport("hid.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool HidD_FreePreparsedData(IntPtr preparsedData);

    [LibraryImport("hid.dll")]
    private static partial int HidP_GetCaps(IntPtr preparsedData, ref HidCaps capabilities);

    [LibraryImport("hid.dll")]
    private static unsafe partial int HidP_GetButtonCaps(
        int reportType,
        byte* buttonCaps,
        ref ushort buttonCapsLength,
        IntPtr preparsedData);

    [LibraryImport("hid.dll")]
    private static unsafe partial int HidP_GetValueCaps(
        int reportType,
        byte* valueCaps,
        ref ushort valueCapsLength,
        IntPtr preparsedData);

    [LibraryImport(
        "setupapi.dll",
        EntryPoint = "SetupDiGetClassDevsW",
        SetLastError = true,
        StringMarshalling = StringMarshalling.Utf16)]
    private static partial IntPtr SetupDiGetClassDevs(
        ref Guid classGuid,
        string? enumerator,
        IntPtr parentWindow,
        uint flags);

    [LibraryImport("setupapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool SetupDiEnumDeviceInterfaces(
        IntPtr deviceInfoSet,
        IntPtr deviceInfoData,
        ref Guid interfaceClassGuid,
        uint memberIndex,
        ref DeviceInterfaceData deviceInterfaceData);

    [LibraryImport(
        "setupapi.dll",
        EntryPoint = "SetupDiGetDeviceInterfaceDetailW",
        SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool SetupDiGetDeviceInterfaceDetail(
        IntPtr deviceInfoSet,
        ref DeviceInterfaceData deviceInterfaceData,
        IntPtr deviceInterfaceDetailData,
        uint deviceInterfaceDetailDataSize,
        out uint requiredSize,
        IntPtr deviceInfoData);

    [LibraryImport("setupapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool SetupDiDestroyDeviceInfoList(IntPtr deviceInfoSet);

    [LibraryImport(
        "kernel32.dll",
        EntryPoint = "CreateFileW",
        SetLastError = true,
        StringMarshalling = StringMarshalling.Utf16)]
    private static partial SafeFileHandle CreateFile(
        string fileName,
        uint desiredAccess,
        uint shareMode,
        IntPtr securityAttributes,
        uint creationDisposition,
        uint flagsAndAttributes,
        IntPtr templateFile);

    [LibraryImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static unsafe partial bool DeviceIoControl(
        SafeFileHandle device,
        uint ioControlCode,
        IntPtr inputBuffer,
        uint inputBufferSize,
        IntPtr outputBuffer,
        uint outputBufferSize,
        IntPtr bytesReturned,
        NativeOverlapped* overlapped);

    [LibraryImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static unsafe partial bool CancelIoEx(
        SafeFileHandle fileHandle,
        NativeOverlapped* overlapped);

    private sealed class WindowsHidKernel : IWindowsHidKernel
    {
        internal static WindowsHidKernel Instance { get; } = new();

        private WindowsHidKernel()
        {
        }

        public unsafe IntPtr AllocateNativeOverlapped(
            ThreadPoolBoundHandle boundHandle,
            NativeCompletionContext completionContext,
            byte[] pinData) =>
            (IntPtr)boundHandle.AllocateNativeOverlapped(
                CompletionTrampoline,
                completionContext,
                pinData);

        public unsafe void FreeNativeOverlapped(
            ThreadPoolBoundHandle boundHandle,
            IntPtr overlapped) =>
            boundHandle.FreeNativeOverlapped((NativeOverlapped*)overlapped);

        public unsafe NativeCallResult DeviceIoControl(
            SafeFileHandle fileHandle,
            uint controlCode,
            IntPtr input,
            uint inputLength,
            IntPtr output,
            uint outputLength,
            IntPtr overlapped)
        {
            bool succeeded = WindowsHidNative.DeviceIoControl(
                fileHandle,
                controlCode,
                input,
                inputLength,
                output,
                outputLength,
                IntPtr.Zero,
                (NativeOverlapped*)overlapped);
            int errorCode = Marshal.GetLastPInvokeError();
            return new NativeCallResult(succeeded, errorCode);
        }

        public unsafe NativeCallResult CancelIoEx(
            SafeFileHandle fileHandle,
            IntPtr overlapped)
        {
            bool succeeded = WindowsHidNative.CancelIoEx(
                fileHandle,
                (NativeOverlapped*)overlapped);
            int errorCode = Marshal.GetLastPInvokeError();
            return new NativeCallResult(succeeded, errorCode);
        }

        private static unsafe void CompletionTrampoline(
            uint errorCode,
            uint bytesTransferred,
            NativeOverlapped* overlapped)
        {
            object? state = ThreadPoolBoundHandle.GetNativeOverlappedState(overlapped);
            ((NativeCompletionContext)state!).Complete(errorCode, bytesTransferred);
        }
    }
}
