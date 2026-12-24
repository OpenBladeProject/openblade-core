namespace OpenBlade.NativeCustody;

// The exit of a native Service process that left no drain record: the record
// `exited-PID-CREATED.bin` beside its launch. A process holds its generation's
// attempt custody until it ends, so only a caller that acquired that custody
// has proof of the exit; no process id, time or service state replaces it.
// Until every refusal check has passed the exit is pending: admission treats
// it as present, and nothing has been written.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed record NativeProcessExit(string Epoch, string Path, byte[] Bytes)
{
    // A rerun after an interruption finds and keeps the identical record.
    internal void Publish(WindowsNativeEpochFiles files)
    {
        if (ManagedMailboxRecovery.ReadOptional(files, Path) is null) { files.Publish(Path, Bytes); }
        using var held = files.OpenFile(Path);
        WindowsNativeEpochFiles.RequireExact(held, Bytes);
    }
}
