using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using Microsoft.Win32.SafeHandles;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// Custody's reads past locks taken as any user's read handle takes them, on
// real files.
[SupportedOSPlatform("windows")]
public sealed class NativeEpochStreamTests : IDisposable
{
    // Longer than one view and one copy buffer, with no two equal pages.
    private static readonly byte[] Bytes = [.. Enumerable.Range(0, 200_000).Select(i => (byte)((i * 7 / 5) + (i / 251)))];
    private readonly WindowsNativeEpochFiles files = WindowsNativeEpochFiles.CreatePrivateFixture();
    private readonly string root, path;

    public NativeEpochStreamTests()
    {
        root = files.Root;
        path = Path.Combine(root, "package.exe");
        File.WriteAllBytes(path, Bytes);
    }

    public void Dispose()
    {
        string? staging = files.Staging;
        files.Dispose();
        Directory.Delete(root, recursive: true);
        if (staging is not null && Directory.Exists(staging)) { Directory.Delete(staging, recursive: true); }
    }

    private static FileStream Reader(string path) =>
        new(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);

    // Every way custody reads a held file, each from the file's start.
    public static TheoryData<string, Func<Stream, byte[]>> Reads => new()
    {
        { "array", stream => { byte[] all = new byte[Bytes.Length + 1]; int length = 0;
            while (stream.Read(all, length, all.Length - length) is > 0 and int read) { length += read; }
            return all[..length]; } },
        { "span", stream => { byte[] all = new byte[Bytes.Length]; stream.ReadExactly(all.AsSpan()); return all; } },
        { "byte", stream => { var all = new List<byte>(); while (stream.ReadByte() is >= 0 and int value) { all.Add((byte)value); } return [.. all]; } },
        { "copy", stream => { using var all = new MemoryStream(); stream.CopyTo(all); return all.ToArray(); } },
        { "copy async", stream => { using var all = new MemoryStream(); stream.CopyToAsync(all).GetAwaiter().GetResult(); return all.ToArray(); } },
        { "array async", stream => { byte[] all = new byte[Bytes.Length]; int length = 0;
#pragma warning disable CA1835 // The array overload is the one under test.
            while (stream.ReadAsync(all, length, all.Length - length).GetAwaiter().GetResult() is > 0 and int read) { length += read; }
#pragma warning restore CA1835
            return all; } },
        { "memory async", stream => { byte[] all = new byte[Bytes.Length]; stream.ReadExactlyAsync(all).AsTask().GetAwaiter().GetResult(); return all; } },
    };

    [Theory]
    [MemberData(nameof(Reads))]
    public void EveryReadGivesTheFilesOwnBytesPastALock(string kind, Func<Stream, byte[]> read)
    {
        foreach ((long start, long length) in new[] { (0L, long.MaxValue), (100_000, 1), (Bytes.Length - 1, 1), (Bytes.Length, 1) })
        {
            using var holder = Reader(path);
            holder.Lock(start, length);
            using var held = files.OpenFile(path);
            Assert.True(read(held).AsSpan().SequenceEqual(Bytes), $"{kind}, lock {start}+{length}");
            Assert.Equal(Bytes.Length, held.Position);
        }
    }

    [Fact]
    public void AHashPastALockIsTheFilesHash()
    {
        using var holder = Reader(path);
        holder.Lock(0, long.MaxValue);
        using var held = files.OpenFile(path);
        Assert.Equal(SHA256.HashData(Bytes), SHA256.HashData(held));
        held.Position = 5;
        Assert.Equal(Bytes[5], held.ReadByte());
    }

    [Fact]
    public void AnEmptyFileIsEmptyUnderALock()
    {
        string empty = Path.Combine(root, "empty.bin");
        File.WriteAllBytes(empty, []);
        using var holder = Reader(empty);
        holder.Lock(0, 1);
        using var held = files.OpenFile(empty);
        Assert.Equal(0, held.Read(new byte[4], 0, 4));
    }

    // A lock that waits for another is granted when that one goes, so no
    // moment without a lock has to come.
    [Fact]
    public async Task ALockThatWaitedAndIsGrantedDuringTheReadsRefusesNone()
    {
        byte[] record = Bytes[..64];
        files.Publish(Path.Combine(root, "current.bin"), record);
        string current = Path.Combine(root, "current.bin");
        using var first = Reader(current);
        using var second = Reader(current);
        first.Lock(0, 1);
        using var waiting = new WaitingLock(second);
        await Task.Delay(100);
        Assert.False(waiting.Granted.IsCompleted);
        Assert.Equal(record, files.ReadCurrent());
        first.Unlock(0, 1);
        do { Assert.Equal(record, files.ReadCurrent()); } while (!waiting.Granted.IsCompleted);
        Assert.True(await waiting.Granted);
        Assert.ThrowsAny<IOException>(() => File.ReadAllBytes(current));
        Assert.Equal(record, files.ReadCurrent());
    }

    // A lock hides no change: other bytes, another length and a missing file
    // are refused as without one.
    [Fact]
    public void ALockHidesNoChange()
    {
        string record = Path.Combine(root, "record.bin");
        files.Publish(record, Bytes[..64]);
        using (var holder = Reader(record))
        {
            holder.Lock(0, long.MaxValue);
            byte[] other = Bytes[..64];
            other[63] ^= 1;
            foreach (byte[] expected in new[] { other, Bytes[..63], Bytes[..65] })
            {
                using var held = files.OpenFile(record);
                Assert.Throws<InvalidDataException>(() => WindowsNativeEpochFiles.RequireExact(held, expected));
            }
            using var same = files.OpenFile(record);
            WindowsNativeEpochFiles.RequireExact(same, Bytes[..64]);
        }
        File.Delete(record);
        Assert.ThrowsAny<IOException>(() => files.OpenFile(record));
    }

    // A blocking LockFileEx through a second handle, on its own thread.
    private sealed class WaitingLock : IDisposable
    {
        private readonly FileStream holder;

        public WaitingLock(FileStream holder)
        {
            this.holder = holder;
            Granted = Task.Factory.StartNew(() =>
            {
                var overlapped = default(NativeOverlapped);
                return LockFileEx(holder.SafeFileHandle, 2, 0, 1, 0, ref overlapped);
            }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        }

        public Task<bool> Granted { get; }

        public void Dispose() => holder.Dispose();

        [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool LockFileEx(SafeFileHandle file, uint flags, uint reserved,
            uint lengthLow, uint lengthHigh, ref NativeOverlapped overlapped);
    }
}
