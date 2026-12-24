using System.ComponentModel;
using System.IO.MemoryMappedFiles;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using Microsoft.Win32.SafeHandles;

namespace OpenBlade.NativeCustody;

// Reads a held file past another handle's byte-range lock.
//
// Every user may read the public native root, and read access is enough to
// lock a byte range of a file exclusively. Such a lock fails every other
// handle's ReadFile with ERROR_LOCK_VIOLATION, whatever the share modes, for
// as long as its owner likes, and one that waits is granted as soon as the
// range is free. NTFS applies byte-range locks to ReadFile and WriteFile
// alone, never to a mapped view, so what a lock refuses is read through a
// view of the same handle: the file's own bytes, at once. No read here waits
// or repeats, and no other failure is passed over.
//
// FileStream sends a derived class's span and asynchronous reads through this
// one Read, but not ReadByte or CopyTo.
[SupportedOSPlatform("windows")]
internal sealed class NativeEpochStream(SafeFileHandle handle) : FileStream(handle, FileAccess.Read, bufferSize: 0)
{
    private const int LockViolation = unchecked((int)0x80070000) | NativeCustodyAdmission.LockViolation;

    public override int Read(byte[] buffer, int offset, int count)
    {
        try { return base.Read(buffer, offset, count); }
        catch (IOException refused) when (refused.HResult == LockViolation) { }
        int wanted = (int)Math.Min(count, Math.Max(0, Length - Position));
        // A lock may lie past the end, where there is nothing to read or map.
        if (wanted == 0) { return 0; }
        using var file = MemoryMappedFile.CreateFromFile(SafeFileHandle, null, 0, MemoryMappedFileAccess.Read,
            HandleInheritability.None, leaveOpen: true);
        using var view = file.CreateViewAccessor(Position, wanted, MemoryMappedFileAccess.Read);
        // The system copies it, so a page the disk cannot supply is an error
        // and does not end the process.
        if (!ReadProcessMemory(GetCurrentProcess(), view.SafeMemoryMappedViewHandle.DangerousGetHandle() + (nint)view.PointerOffset,
            ref buffer[offset], (nuint)wanted, out _))
        {
            throw new IOException("A locked native epoch file could not be read.", new Win32Exception(Marshal.GetLastPInvokeError()));
        }
        Position += wanted;
        return wanted;
    }

    public override int ReadByte()
    {
        byte[] one = new byte[1];
        return Read(one, 0, 1) == 0 ? -1 : one[0];
    }

    public override void CopyTo(Stream destination, int bufferSize)
    {
        ValidateCopyToArguments(destination, bufferSize);
        byte[] buffer = new byte[bufferSize];
        while (Read(buffer, 0, buffer.Length) is > 0 and int read) { destination.Write(buffer, 0, read); }
    }

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern nint GetCurrentProcess();

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ReadProcessMemory(nint process, nint address, ref byte buffer, nuint size, out nuint read);
}
