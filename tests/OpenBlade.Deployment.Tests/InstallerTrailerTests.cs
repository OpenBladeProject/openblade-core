using System.Buffers.Binary;
using System.Formats.Asn1;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using OpenBlade.NativeCustody;
using OpenBlade.NativeInventoryTool;
using TestReleaseKey = OpenBlade.Deployment.Tests.NativeReleasePackageTests.TestReleaseKey;

namespace OpenBlade.Deployment.Tests;

// The signed manifest behind an installer, read back from inert synthetic bundles. Nothing here starts a file.
[SupportedOSPlatform("windows")]
public sealed class InstallerTrailerTests : IDisposable
{
    private const string Version = "65535.1.2.3";
    private const int BurnSection = 512;
    private const string None = "no trailer", Damaged = "damaged", Accepted = "accepted";
    private static readonly byte[] Bare = WindowsNativeInventoryBurnExtractorTests.ManagedOnlyBundle(new Dictionary<string, byte[]>
    {
        ["OpenBlade.Service.dll"] = [2],
        ["OpenBlade.Service.deps.json"] = [3],
        ["OpenBlade.Service.runtimeconfig.json"] = [4, 0],
    });

    private readonly string root = Directory.CreateTempSubdirectory("openblade-trailer-").FullName;
    private readonly TestReleaseKey key = new(), other = new();
    private readonly ThrowawayAuthenticode authenticode = new();

    public void Dispose()
    {
        key.Dispose(); other.Dispose(); authenticode.Dispose();
        Directory.Delete(root, recursive: true);
    }

    private byte[] Manifest(byte[] bundle) =>
        NativeReleasePackageTests.Manifest(key.Id, bundle.Length, NativeCanonical.Digest(bundle), "1.2.3", sequence: 1);

    // Written by hand, so that the reader is not only tested against its own writer.
    private static byte[] Trailer(long bundle, byte[] manifest, byte[] signature, int? manifestBytes = null, int format = 1)
    {
        byte[] footer = new byte[32];
        BinaryPrimitives.WriteInt64LittleEndian(footer, bundle);
        BinaryPrimitives.WriteInt32LittleEndian(footer.AsSpan(8), manifestBytes ?? manifest.Length);
        BinaryPrimitives.WriteInt32LittleEndian(footer.AsSpan(12), format);
        "OPENBLADE-REL\r\n\x1a"u8.CopyTo(footer.AsSpan(16));
        return [.. manifest, .. signature, .. footer];
    }

    private byte[] Trailer(byte[] bundle)
    {
        byte[] manifest = Manifest(bundle);
        return Trailer(bundle.Length, manifest, key.Sign(manifest));
    }

    private OpenBladeVerifiedRelease Verify(InstallerTrailer trailer) => OpenBladeSignedReleaseVerifier.VerifyRelease(
        trailer.Manifest, trailer.Signature, NativeReleaseTrust.ForTests(key.Spki));

    // The last manifest that was accepted, because a sweep asks for the same one thousands of times.
    private (string Signed, OpenBladeVerifiedRelease? Release) verified = ("", null);

    // The reader's answer, and behind it the answer of the verifier that a package opening uses.
    private async Task<string> Outcome(byte[] file)
    {
        using var stream = new MemoryStream(file, writable: false);
        try
        {
            var trailer = InstallerTrailer.Read(stream, default);
            if (trailer is null) { return None; }
            string signed = Convert.ToHexString([.. trailer.Manifest, .. trailer.Signature]);
            if (signed != verified.Signed) { verified = (signed, Verify(trailer)); }
            await OpenBladeSignedReleaseVerifier.VerifyInstallerAsync(trailer.Bundle, verified.Release!);
            return Accepted;
        }
        catch (InvalidDataException) { return Damaged; }
        catch (OpenBladeReleaseVerificationException refused) { return refused.Failure.ToString(); }
    }

    private byte[] Bundle(bool signedEngine) => signedEngine ? authenticode.SignEngine(Bare) : Bare;

    private static byte[] Changed(byte[] file, int offset, byte difference = 1)
    {
        byte[] copy = [.. file];
        copy[offset] ^= difference;
        return copy;
    }

    private static byte[] With(byte[] file, int offset, int value)
    {
        byte[] copy = [.. file];
        BinaryPrimitives.WriteInt32LittleEndian(copy.AsSpan(offset), value);
        return copy;
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(true, true)]
    public async Task TheReaderGivesBackTheBytesThatWereSigned(bool signedEngine, bool signedOutside)
    {
        byte[] bundle = Bundle(signedEngine), manifest = Manifest(bundle), signature = key.Sign(manifest);
        byte[] file = [.. bundle, .. Trailer(bundle.Length, manifest, signature)];
        if (signedOutside) { file = authenticode.Sign(file); }
        Assert.Equal(Accepted, await Outcome(file));

        using var stream = new MemoryStream(file, writable: false);
        var trailer = InstallerTrailer.Read(stream, default)!;
        Assert.Equal(manifest, trailer.Manifest);
        Assert.Equal(signature, trailer.Signature);
        Assert.Equal(bundle.Length, trailer.Bundle.Length);
        foreach (int chunk in new[] { 1, 3, 64, bundle.Length + 1 })
        {
            Assert.Equal(bundle, await Copy(trailer.Bundle, chunk, readAsync: false));
            Assert.Equal(bundle, await Copy(trailer.Bundle, chunk, readAsync: true));
        }

        // The extractor takes the view as it takes the original file.
        using var original = new MemoryStream(bundle, writable: false);
        Assert.Equal(WindowsNativeInventoryBurnExtractor.ReadManagedDeclarations(original, Version, default).AsEnumerable(),
            WindowsNativeInventoryBurnExtractor.ReadManagedDeclarations(trailer.Bundle, Version, default).AsEnumerable());

        Assert.False(trailer.Bundle.CanWrite);
        Assert.Throws<NotSupportedException>(() => trailer.Bundle.Write([1]));
        Assert.Throws<NotSupportedException>(() => trailer.Bundle.SetLength(1));
        Assert.Throws<ArgumentOutOfRangeException>(() => trailer.Bundle.Position = -1);
        Assert.Equal(bundle.Length - 2, trailer.Bundle.Seek(-2, SeekOrigin.End));
        Assert.Equal(bundle[^2], trailer.Bundle.ReadByte());
        Assert.Equal(bundle.Length, trailer.Bundle.Seek(1, SeekOrigin.Current));
        Assert.Equal(-1, trailer.Bundle.ReadByte());
        Assert.Throws<IOException>(() => trailer.Bundle.Seek(-1, SeekOrigin.Begin));
        Assert.Equal(bundle.Length, trailer.Bundle.Position);
        trailer.Bundle.Seek(5, SeekOrigin.End);
        Assert.Equal(-1, trailer.Bundle.ReadByte());
        Assert.True(trailer.Bundle.CanRead && trailer.Bundle.CanSeek);
        trailer.Bundle.Dispose();
        Assert.False(trailer.Bundle.CanRead || trailer.Bundle.CanSeek);
        Assert.False(stream.CanRead);
    }

    private static async Task<byte[]> Copy(Stream source, int chunk, bool readAsync)
    {
        using var copy = new MemoryStream();
        byte[] buffer = new byte[chunk];
        source.Position = 0;
        while (true)
        {
            int read = readAsync ? await source.ReadAsync(buffer) : source.Read(buffer);
            if (read == 0) { return copy.ToArray(); }
            copy.Write(buffer, 0, read);
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task OnlyAWholeInstallerHasNoTrailer(bool signedEngine)
    {
        byte[] bundle = Bundle(signedEngine);
        Assert.Equal(None, await Outcome(bundle));
        Assert.Equal(None, await Outcome(authenticode.Sign(bundle)));

        // The caller keeps the file when there is no trailer to return.
        using var stream = new MemoryStream(bundle, writable: false);
        Assert.Null(InstallerTrailer.Read(stream, default));
        Assert.True(stream.CanRead);

        Assert.Equal(Damaged, await Outcome([]));
        Assert.Equal(Damaged, await Outcome(new byte[4096]));
        Assert.Equal(Damaged, await Outcome([.. bundle, 0]));
        Assert.Equal(Damaged, await Outcome([.. bundle, .. new byte[4096]]));
    }

    // Also every cut of the bundle itself. Exactly one cut leaves a whole installer, which says nothing about its trailer.
    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public async Task EveryOtherCutIsDamaged(bool signedEngine, bool signedOutside)
    {
        byte[] bundle = Bundle(signedEngine), file = [.. bundle, .. Trailer(bundle)];
        if (signedOutside) { file = authenticode.Sign(file); }
        for (int length = 0; length < file.Length; length++)
        {
            string expected = length == bundle.Length && !signedOutside ? None : Damaged;
            Assert.True(expected == await Outcome(file[..length]), $"{length} of {file.Length} bytes");
        }
    }

    // A changed byte never makes a valid file, and never one without a trailer. Two parts are not the installer's:
    // the checksum that the outer signature sets, and what is inside its certificate table.
    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public async Task EveryChangedByteIsRefused(bool signedEngine, bool signedOutside)
    {
        byte[] bundle = Bundle(signedEngine), trailer = Trailer(bundle), file = [.. bundle, .. trailer];
        int footer = bundle.Length + trailer.Length - 32, checksum = -1, end = file.Length;
        if (signedOutside)
        {
            file = authenticode.Sign(file);
            checksum = ThrowawayAuthenticode.OptionalHeader(file) + ThrowawayAuthenticode.CheckSum;
            // The record's own header is still the reader's.
            end = file.Length + 8 - BinaryPrimitives.ReadInt32LittleEndian(
                file.AsSpan(ThrowawayAuthenticode.OptionalHeader(file) + ThrowawayAuthenticode.SecurityDirectory + 4));
        }

        for (int offset = 0; offset < end; offset++)
        {
            // The key decides about the manifest and the signature, which takes longer.
            bool signed = offset >= bundle.Length && offset < footer;
            foreach (byte difference in signed ? new byte[] { 1 } : [1, 0x80])
            {
                string outcome = await Outcome(Changed(file, offset, difference));
                bool authenticodeOwn = checksum >= 0 && offset >= checksum && offset < checksum + 4;
                Assert.True(authenticodeOwn ? outcome == Accepted : outcome is not (Accepted or None), $"{offset}: {outcome}");
                if (offset >= footer) { Assert.Equal(Damaged, outcome); }
            }
        }
    }

    // A size in Burn's section that also covers the trailer would make the file look like an installer without one.
    // The signed engine's own place already refuses another UX size.
    [Theory]
    [InlineData(false, 48, false)]
    [InlineData(false, 48, true)]
    [InlineData(false, 52, false)]
    [InlineData(false, 52, true)]
    [InlineData(true, 36, false)]
    [InlineData(true, 36, true)]
    [InlineData(true, 52, false)]
    [InlineData(true, 52, true)]
    public async Task ASizeThatCoversTheTrailerIsDamage(bool signedEngine, int size, bool signedOutside)
    {
        byte[] bundle = Bundle(signedEngine), trailer = Trailer(bundle), file = [.. bundle, .. trailer];
        int field = BurnSection + size;
        file = With(file, field, BinaryPrimitives.ReadInt32LittleEndian(file.AsSpan(field)) + trailer.Length);
        Assert.Equal(Damaged, await Outcome(signedOutside ? authenticode.Sign(file) : file));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task BothCabinetsMustBeWhereBurnRecordsThem(bool signedEngine)
    {
        byte[] bundle = Bundle(signedEngine), file = [.. bundle, .. Trailer(bundle)];
        var parts = WindowsNativeInventoryBurnExtractor.ReadParts(new MemoryStream(bundle), bundle.Length);
        foreach (int cabinet in new[] { parts.Stub, parts.AttachedOffset })
        {
            Assert.Equal(Damaged, await Outcome(Changed(file, cabinet)));
            Assert.Equal(Damaged, await Outcome(Changed(file, cabinet + 8)));
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ATrailerThatDoesNotFitIsRefused(bool signedOutside)
    {
        byte[] bundle = Bundle(signedEngine: true), manifest = Manifest(bundle), signature = key.Sign(manifest), good = Trailer(bundle);
        Task<string> Behind(params byte[][] trailers)
        {
            byte[] file = [.. bundle, .. trailers.SelectMany(bytes => bytes)];
            return Outcome(signedOutside ? authenticode.Sign(file) : file);
        }

        Assert.Equal(Accepted, await Behind(good));

        // Twice, with either length: the first bytes behind the bundle then belong to no trailer, or to two.
        Assert.Equal(Damaged, await Behind(good, good));
        byte[] around = [.. bundle, .. good];
        Assert.Equal(Damaged, await Behind(good, Trailer(around)));
        Assert.Equal(Damaged, await Behind([0], good));
        Assert.Equal(Damaged, await Behind(good, [1]));

        // The codec's limit, also when the parts fit together.
        Assert.Equal(nameof(OpenBladeReleaseVerificationFailure.ManifestInvalid), await Behind(Trailer(bundle.Length, new byte[4096], signature)));
        Assert.Equal(Damaged, await Behind(Trailer(bundle.Length, new byte[4097], signature)));
        Assert.Equal(Damaged, await Behind(Trailer(bundle.Length, [], signature)));
        Assert.Equal(Damaged, await Behind(Trailer(bundle.Length, manifest, new byte[65])));
        Assert.Equal(Damaged, await Behind(Trailer(bundle.Length, manifest, new byte[63])));
        Assert.Equal(Damaged, await Behind(Trailer(bundle.Length, manifest, signature, manifestBytes: -1)));
        Assert.Equal(Damaged, await Behind(Trailer(bundle.Length - 1, manifest, signature, manifestBytes: manifest.Length + 1)));
        Assert.Equal(Damaged, await Behind(Trailer(bundle.Length, manifest, signature, format: 2)));

        // Another installer's trailer: its length is refused here, and its hash by the verifier.
        Assert.Equal(Damaged, await Behind(Trailer(Bare)));
        Assert.Equal(nameof(OpenBladeReleaseVerificationFailure.InstallerHashMismatch), await Behind(Trailer(Changed(bundle, 700))));
        Assert.Equal(nameof(OpenBladeReleaseVerificationFailure.SignatureInvalid), await Behind(Trailer(bundle.Length, manifest, other.Sign(manifest))));
    }

    [Fact]
    public async Task AnOuterSignatureMustEndTheFileRightBehindTheTrailer()
    {
        byte[] bundle = Bundle(signedEngine: true), trailer = Trailer(bundle), whole = [.. bundle, .. trailer];
        byte[] file = authenticode.Sign(whole);
        int header = ThrowawayAuthenticode.OptionalHeader(file), directory = header + ThrowawayAuthenticode.SecurityDirectory;
        int table = BinaryPrimitives.ReadInt32LittleEndian(file.AsSpan(directory)), size = file.Length - table;

        // The lengths of this trailer leave room for zeros; the rest of the test needs at least one.
        Assert.NotEqual(whole.Length, table);
        Assert.Equal(Damaged, await Outcome(Changed(file, table - 1)));

        // More bytes between the two, signed again: zeros too, once they are not only the alignment.
        foreach (byte[] between in new byte[][] { [1], new byte[8], new byte[4096] })
        {
            Assert.Equal(Damaged, await Outcome(authenticode.Sign([.. whole, .. between])));
        }

        // Exactly eight zeros behind a trailer that needs none.
        byte[] aligned = Enumerable.Range(0, 8).Select(digits => NativeReleasePackageTests.Manifest(key.Id, bundle.Length,
                NativeCanonical.Digest(bundle), "1.2.3", (long)Math.Pow(10, digits)))
            .Select(manifest => (byte[])[.. bundle, .. Trailer(bundle.Length, manifest, key.Sign(manifest))])
            .Single(bytes => bytes.Length % 8 == 0);
        Assert.Equal(Accepted, await Outcome(authenticode.Sign(aligned)));
        Assert.Equal(Damaged, await Outcome(authenticode.Sign([.. aligned, .. new byte[8]])));

        // Signed first and extended afterwards: the table does not end the file.
        byte[] first = authenticode.Sign(bundle);
        Assert.Equal(Damaged, await Outcome([.. first, .. Trailer(first)]));
        Assert.Equal(Damaged, await Outcome([.. first, .. trailer]));
        Assert.Equal(Damaged, await Outcome([.. file, 0]));
        Assert.Equal(Damaged, await Outcome([.. file, .. new byte[8]]));
        Assert.Equal(Damaged, await Outcome([.. file, .. trailer]));

        // A directory that names other bytes. The sizes keep the sum right where that is the point.
        Assert.Equal(Damaged, await Outcome(With(With(file, directory, table - 8), directory + 4, size + 8)));
        Assert.Equal(Damaged, await Outcome(With(With(file, directory, table + 8), directory + 4, size - 8)));
        Assert.Equal(Damaged, await Outcome(With(With(file, directory, 512), directory + 4, file.Length - 512)));
        Assert.Equal(Damaged, await Outcome(With(With(file, directory, 0), directory + 4, file.Length)));
        Assert.Equal(Damaged, await Outcome(With(With(file, directory, file.Length), directory + 4, 0)));
        Assert.Equal(Damaged, await Outcome(With(With(file, directory, file.Length + 8), directory + 4, -8)));
        Assert.Equal(Damaged, await Outcome(With(file, directory + 4, size + 8)));
        Assert.Equal(Damaged, await Outcome(With(file, table, size + 8)));

        // A certificate table has at most 1 MiB, also when everything in it is in order.
        const int limit = 1 << 20;
        Assert.Equal(Accepted, await Outcome(WithTable(limit)));
        Assert.Equal(Damaged, await Outcome(WithTable(limit + 8)));
        // No DER: another tag, and a length without its bytes.
        Assert.Equal(Damaged, await Outcome(Changed(file, table + 8)));
        Assert.Equal(Damaged, await Outcome(Changed(file, table + 9, 0x7F)));

        byte[] WithTable(int bytes)
        {
            // The filler leaves 31 bytes for the DER around it, 8 for the record's header and 1 zero.
            var writer = new AsnWriter(AsnEncodingRules.DER);
            using (writer.PushSequence())
            {
                writer.WriteObjectIdentifier("1.2.840.113549.1.7.2");
                using (writer.PushSequence(new Asn1Tag(TagClass.ContextSpecific, 0, isConstructed: true)))
                using (writer.PushSequence()) { writer.WriteOctetString(new byte[bytes - 40]); }
            }

            byte[] message = writer.Encode();
            Assert.Equal(1, bytes - 8 - message.Length);
            byte[] record = new byte[bytes];
            file.AsSpan(table, 8).CopyTo(record);
            message.CopyTo(record, 8);
            return With([.. file[..table], .. With(record, 0, bytes)], directory + 4, bytes);
        }
    }

    // The directory cannot be trusted in a header of another form.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnOuterSignatureNeedsTheUsualHeader(bool signedEngine)
    {
        byte[] bundle = Bundle(signedEngine), file = authenticode.Sign([.. bundle, .. Trailer(bundle)]);
        Assert.Equal(Accepted, await Outcome(file));
        Assert.Equal(Damaged, await Outcome(With(file, ThrowawayAuthenticode.OptionalHeader(file) + 108, 5)));
    }

    // An outer signature replaces the checksum. If it was not zero before, the signed hash does not come back.
    [Fact]
    public async Task AChecksumThatWasNotZeroDoesNotComeBack()
    {
        byte[] bundle = With(Bare, ThrowawayAuthenticode.OptionalHeader(Bare) + ThrowawayAuthenticode.CheckSum, 5);
        byte[] file = [.. bundle, .. Trailer(bundle)];
        Assert.Equal(Accepted, await Outcome(file));
        Assert.Equal(nameof(OpenBladeReleaseVerificationFailure.InstallerHashMismatch), await Outcome(authenticode.Sign(file)));

        // A signature that was taken off again leaves its checksum behind.
        byte[] stripped = [.. Bare, .. Trailer(Bare)];
        Assert.Equal(nameof(OpenBladeReleaseVerificationFailure.InstallerHashMismatch),
            await Outcome(With(stripped, ThrowawayAuthenticode.OptionalHeader(Bare) + ThrowawayAuthenticode.CheckSum, 5)));
    }

    // The length alone refuses it. Its low 32 bits are the length of a whole installer.
    [Fact]
    public void AFileOfMoreThanFourGigabytesIsRefused()
    {
        using var stream = new HugeStream(Bare);
        Assert.Throws<InvalidDataException>(() => InstallerTrailer.Read(stream, default));
    }

    private sealed class HugeStream(byte[] bytes) : MemoryStream(bytes, writable: false)
    {
        public override long Length => base.Length + (1L << 32);
    }

    [Fact]
    public void ReadingStopsWhenItIsCanceled()
    {
        using var stream = new MemoryStream([.. Bare, .. Trailer(Bare)], writable: false);
        Assert.Throws<OperationCanceledException>(() => InstallerTrailer.Read(stream, new(canceled: true)));
        Assert.True(stream.CanRead);
    }

    private string Put(string name, byte[] bytes)
    {
        string path = Path.Combine(root, name);
        File.WriteAllBytes(path, bytes);
        return path;
    }

    private string Output => Path.Combine(root, "OpenBlade-Setup.exe");

    private (int Exit, string Text) Write(string installer, byte[] manifest, byte[] signature)
    {
        using var output = new StringWriter();
        using var error = new StringWriter();
        int exit = NativeInventoryToolApplication.Run(
            ["trailer", installer, Put("release.json", manifest), Put("release.sig", signature), Output], output, error);
        return (exit, exit == 0 ? output.ToString() : error.ToString());
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void TheToolWritesTheTrailer(bool signedEngine)
    {
        byte[] bundle = Bundle(signedEngine), manifest = Manifest(bundle), signature = key.Sign(manifest);
        var (exit, text) = Write(Put("bundle.exe", bundle), manifest, signature);
        Assert.True(exit == 0, text);
        byte[] written = File.ReadAllBytes(Output);
        Assert.Equal([.. bundle, .. Trailer(bundle.Length, manifest, signature)], written);
        Assert.Contains($"\"size\":{written.Length},\"sha256\":\"{NativeCanonical.Digest(written)}\"", text, StringComparison.Ordinal);

        // It never replaces a file, also not its own.
        Assert.Equal(1, Write(Path.Combine(root, "bundle.exe"), manifest, signature).Exit);
        Assert.Equal(written, File.ReadAllBytes(Output));
        Assert.Equal(4, Directory.GetFiles(root).Length);
    }

    // The output has its name only when it is complete, also when the process is stopped halfway.
    [Fact]
    public void TheToolGivesTheOutputItsNameLast()
    {
        using var named = new ManualResetEventSlim();
        var events = new System.Collections.Concurrent.ConcurrentQueue<(WatcherChangeTypes Change, string? Name)>();
        using var watcher = new FileSystemWatcher(root, "*OpenBlade-Setup.exe*") { NotifyFilter = NotifyFilters.FileName };
        void Seen(object? _, FileSystemEventArgs change)
        {
            events.Enqueue((change.ChangeType, change.Name));
            if (change.Name == Path.GetFileName(Output)) { named.Set(); }
        }

        watcher.Created += Seen;
        watcher.Renamed += Seen;
        watcher.EnableRaisingEvents = true;
        byte[] manifest = Manifest(Bare);
        var (exit, text) = Write(Put("bundle.exe", Bare), manifest, key.Sign(manifest));
        Assert.True(exit == 0, text);
        Assert.True(named.Wait(TimeSpan.FromSeconds(30)));
        Assert.Equal(WatcherChangeTypes.Renamed, events.Single(change => change.Name == Path.GetFileName(Output)).Change);
    }

    [Fact]
    public void TheToolRefusesWhatTheReaderCouldNotReadBack()
    {
        void Refuse(byte[] bundle, string reason, byte[]? manifest = null, byte[]? signature = null)
        {
            manifest ??= Manifest(bundle);
            var (exit, text) = Write(Put("bundle.exe", bundle), manifest, signature ?? key.Sign(manifest));
            Assert.Equal(1, exit);
            Assert.Contains(reason, text, StringComparison.Ordinal);
            Assert.False(File.Exists(Output));
            Assert.Equal(3, Directory.GetFiles(root).Length);
        }

        const string bare = "nothing behind it and no signature of the whole file";
        Refuse([.. Bare, .. Trailer(Bare)], bare);
        Refuse(authenticode.Sign(Bare), bare);
        Refuse(authenticode.Sign(authenticode.SignEngine(Bare)), bare);
        Refuse(With(Bare, ThrowawayAuthenticode.OptionalHeader(Bare) + ThrowawayAuthenticode.CheckSum, 5), bare);
        Refuse([.. Bare, 0], bare);
        Refuse(Bare, "another installer", Manifest(Changed(Bare, 700)));
        Refuse(Bare, "another installer", Manifest([.. Bare, 0]));
        Refuse(Bare, "between 1 and 4096 bytes", new byte[4097]);
        Refuse(Bare, "between 1 and 64 bytes", signature: []);
        Refuse(Bare, "between 1 and 64 bytes", signature: new byte[65]);
        Refuse(Bare, "exactly 64 bytes", signature: new byte[63]);
        Refuse(Bare, "manifest", "{}"u8.ToArray());
    }

    // An installer of 64 MiB, written and read with at most 2 MiB of memory.
    [Fact]
    public async Task ALargeInstallerStaysOnTheDisk()
    {
        const int cabinet = 64 << 20, allowed = 2 << 20;
        int start = WindowsNativeInventoryBurnExtractor.ReadParts(new MemoryStream(Bare), Bare.Length).AttachedOffset;
        string source = Put("large.exe", With(Bare[..(start + 12)], BurnSection + 52, cabinet));
        string sha256;
        using (FileStream large = new(source, FileMode.Open, FileAccess.ReadWrite))
        {
            large.SetLength(start + (long)cabinet);
            large.Position = start + 8;
            large.Write(BitConverter.GetBytes(cabinet));
            large.Position = 0;
            sha256 = Convert.ToHexStringLower(SHA256.HashData(large));
        }

        byte[] manifest = NativeReleasePackageTests.Manifest(key.Id, start + (long)cabinet, sha256, "1.2.3", sequence: 1);
        long before = GC.GetAllocatedBytesForCurrentThread();
        var (exit, text) = Write(source, manifest, key.Sign(manifest));
        long written = GC.GetAllocatedBytesForCurrentThread() - before;
        Assert.True(exit == 0, text);

        using FileStream staged = new(Output, FileMode.Open, FileAccess.Read, FileShare.Read);
        before = GC.GetAllocatedBytesForCurrentThread();
        var trailer = InstallerTrailer.Read(staged, default)!;
        string read = Convert.ToHexStringLower(SHA256.HashData(trailer.Bundle));
        long readBytes = GC.GetAllocatedBytesForCurrentThread() - before;
        Assert.Equal(sha256, read);
        Assert.True(written < allowed && readBytes < allowed, $"written with {written} bytes, read with {readBytes}");

        trailer.Bundle.Position = 0;
        await OpenBladeSignedReleaseVerifier.VerifyInstallerAsync(trailer.Bundle,
            Verify(trailer));
    }
}
