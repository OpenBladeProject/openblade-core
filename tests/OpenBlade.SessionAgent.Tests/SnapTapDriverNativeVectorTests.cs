using System.Buffers.Binary;
using System.Text;
using System.Text.Json;
using OpenBlade.Platform;

namespace OpenBlade.SessionAgent.Tests;

// The native Razer-driver profile lookup, RzCommon hook codec, hook-session
// ordering and endpoint admission are pinned against the managed classes they
// port: RazerSnapTapDriverProfiles, RazerSnapTapDriverProtocol,
// RazerSnapTapHookSession over a scripted transport, and
// RazerSnapTapDriverAdmission.Evaluate over recorded snapshots. Every row
// holds its inputs and the managed outputs; the platform crate replays the
// profile, codec and session rows and openblade-windows-host the admission
// rows. A record is written as its length and its nonzero bytes.
public sealed class SnapTapDriverNativeVectorTests
{
    private const string VectorFile = "snap-tap-driver-vectors.txt";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_SNAP_TAP_DRIVER_VECTORS";
    private static readonly RazerKeyboardHookPurpose[] Purposes =
        [RazerKeyboardHookPurpose.SnapTap, RazerKeyboardHookPurpose.FunctionRow, RazerKeyboardHookPurpose.Combined];

    [Fact]
    public void NativeVectors_MatchManagedDriverContract()
    {
        string recorded = Record();
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, VectorFile), recorded, new UTF8Encoding(false));
            return;
        }
        string expected = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, VectorFile)).ReplaceLineEndings("\n");
        Assert.Equal(expected, recorded);
    }

    private static string Record()
    {
        var text = new StringBuilder();
        text.Append("# Recorded by SnapTapDriverNativeVectorTests; regenerate with ")
            .Append(Regenerate).Append(" set to this directory.\n");
        RecordProfiles(text);
        RecordCodec(text);
        RecordSession(text);
        RecordAdmission(text);
        return text.ToString();
    }

    private static string Bytes(ReadOnlySpan<byte> record)
    {
        var parts = new List<string> { record.Length.ToString("X", null) };
        for (int index = 0; index < record.Length; index++)
        {
            if (record[index] != 0)
            {
                parts.Add($"{index:X}={record[index]:X2}");
            }
        }
        return string.Join(',', parts);
    }

    private static string Try(Func<byte[]> encode)
    {
        try
        {
            return Bytes(encode());
        }
        catch (ArgumentOutOfRangeException)
        {
            return "throw";
        }
    }

    private static string Text(string? value) => value ?? "<null>";

    // profile|name|id|automatic|validated|service|file|control|control ancestor|hardware id|keyboard|keyboard ancestor
    // find|bios manufacturer|bios product|system manufacturer|system product|found name or ~
    private static void RecordProfiles(StringBuilder text)
    {
        text.Append("# profile|name|id|automatic|validated|service|file|control prefix|control ancestor|keyboard hardware id|keyboard prefix|keyboard ancestor\n");
        foreach (RazerSnapTapDriverProfile profile in RazerSnapTapDriverProfiles.All)
        {
            text.Append($"profile|{profile.ProductName}|{profile.ProductId}|{Bit(profile.AutomaticInstallationAvailable)}|{Bit(profile.PhysicallyValidated)}|{profile.DeviceService}|{profile.DeviceFileName}|{profile.ControlInstancePrefix}|{profile.ControlAncestorPrefix}|{profile.KeyboardHardwareId}|{profile.KeyboardInstancePrefix}|{profile.KeyboardAncestorPrefix}\n");
        }
        text.Append("# find|bios manufacturer|bios product|system manufacturer|system product|profile or ~\n");
        var cases = new List<(string?, string?, string?, string?)>();
        foreach (RazerSnapTapDriverProfile profile in RazerSnapTapDriverProfiles.All)
        {
            cases.Add(("Razer", profile.ProductName, "Razer", profile.ProductName));
        }
        string name = RazerSnapTapDriverProfiles.All[0].ProductName;
        cases.AddRange(
        [
            ("razer", name, "Razer", name),
            ("Razer", name, "RAZER", name),
            ("Razer ", name, "Razer", name),
            ("Razer", name, "Razer", "Blade 16 - RZ09-0528"),
            ("Razer", name.ToUpperInvariant(), "Razer", name.ToUpperInvariant()),
            ("Razer", name + " ", "Razer", name + " "),
            ("Razer", "Blade 15 - RZ09-0369", "Razer", "Blade 15 - RZ09-0369"),
            ("Razer", "Blade 16 - RZ09-0581x", "Razer", "Blade 16 - RZ09-0581x"),
            ("Razer", "", "Razer", ""),
            (null, name, "Razer", name),
            ("Razer", null, "Razer", null),
            ("Razer", name, null, name),
            (null, null, null, null),
        ]);
        foreach ((string? biosManufacturer, string? biosProduct, string? systemManufacturer, string? systemProduct) in cases)
        {
            RazerSnapTapDriverProfile? found = RazerSnapTapDriverProfiles.Find(
                biosManufacturer, biosProduct, systemManufacturer, systemProduct);
            text.Append($"find|{Text(biosManufacturer)}|{Text(biosProduct)}|{Text(systemManufacturer)}|{Text(systemProduct)}|{found?.ProductName ?? "~"}\n");
        }
    }

    // Constant rows pin the request codes and lengths;
    // encode|kind|purpose|scan|record or throw; index and enabled rows; the
    // decode rows hold their record, the length the driver reported and the
    // managed decision.
    private static void RecordCodec(StringBuilder text)
    {
        text.Append("# constant|name|value\n");
        (string Name, long Value)[] constants =
        [
            ("NotificationIoControlCode", RazerSnapTapDriverProtocol.NotificationIoControlCode),
            ("SendInputIoControlCode", RazerSnapTapDriverProtocol.SendInputIoControlCode),
            ("SetInputHookIoControlCode", RazerSnapTapDriverProtocol.SetInputHookIoControlCode),
            ("ClearInputHookIoControlCode", RazerSnapTapDriverProtocol.ClearInputHookIoControlCode),
            ("EnumInputHookIoControlCode", RazerSnapTapDriverProtocol.EnumInputHookIoControlCode),
            ("EnableInputHookIoControlCode", RazerSnapTapDriverProtocol.EnableInputHookIoControlCode),
            ("HookIndexLength", RazerSnapTapDriverProtocol.HookIndexLength),
            ("OutputLength", RazerSnapTapDriverProtocol.OutputLength),
            ("ClearHookLength", RazerSnapTapDriverProtocol.ClearHookLength),
            ("HookRecordLength", RazerSnapTapDriverProtocol.HookRecordLength),
            ("NotificationLength", RazerSnapTapDriverProtocol.NotificationLength),
            ("EnumTerminalWin32ErrorCode", RazerSnapTapDriverProtocol.EnumTerminalWin32ErrorCode),
            ("MaximumHookEnumerationCount", RazerSnapTapDriverProtocol.MaximumHookEnumerationCount),
        ];
        foreach ((string name, long value) in constants)
        {
            text.Append($"constant|{name}|{value:X}\n");
        }
        text.Append("# encode|kind|purpose|scan|record or throw\n");
        ushort[] scans = [0x00, 0x1E, 0x1F, 0x20, 0x3A, 0x3B, 0x40, 0x44, 0x45, 0x56, 0x57, 0x58, 0x59, 0x11E, 0xFFFF];
        foreach (RazerKeyboardHookPurpose purpose in Purposes)
        {
            text.Append($"scans|{purpose}|{string.Join(',', RazerSnapTapDriverProtocol.ScanCodes(purpose).Select(scan => scan.ToString("X2", null)))}\n");
            foreach (ushort scan in scans)
            {
                text.Append($"encode|hook|{purpose}|{scan:X2}|{Try(() => RazerSnapTapDriverProtocol.EncodeHook(scan, purpose))}\n");
                text.Append($"encode|clear|{purpose}|{scan:X2}|{Try(() => RazerSnapTapDriverProtocol.EncodeClearHook(scan, purpose))}\n");
                text.Append($"encode|down|{purpose}|{scan:X2}|{Try(() => RazerSnapTapDriverProtocol.EncodeOutput(new SnapTapKeyStroke(scan, true), purpose))}\n");
                text.Append($"encode|up|{purpose}|{scan:X2}|{Try(() => RazerSnapTapDriverProtocol.EncodeOutput(new SnapTapKeyStroke(scan, false), purpose))}\n");
            }
        }
        foreach (uint index in new uint[] { 0, 1, 255, 256, 0x01020304, uint.MaxValue })
        {
            text.Append($"index|{index}|{Bytes(RazerSnapTapDriverProtocol.EncodeHookIndex(index))}\n");
        }
        text.Append($"enabled|1|{Bytes(RazerSnapTapDriverProtocol.EncodeHookEnabled(true))}\n");
        text.Append($"enabled|0|{Bytes(RazerSnapTapDriverProtocol.EncodeHookEnabled(false))}\n");

        text.Append("# hook|case|record|reported length|type:scan or none|purpose:owned per purpose\n");
        var hooks = new List<(string, byte[], int)>();
        foreach (ushort scan in RazerSnapTapDriverProtocol.ScanCodes(RazerKeyboardHookPurpose.Combined))
        {
            byte[] owned = RazerSnapTapDriverProtocol.EncodeHook(scan, RazerKeyboardHookPurpose.Combined);
            hooks.Add(($"owned-{scan:X2}", owned, owned.Length));
        }
        byte[] a = RazerSnapTapDriverProtocol.EncodeHook(0x1E);
        hooks.Add(("released", With(a, 12, 1), a.Length));
        hooks.Add(("extra-byte", With(a, 0x123, 7), a.Length));
        hooks.Add(("leading-byte", With(a, 0, 1), a.Length));
        hooks.Add(("mouse-type", With(a, 4, 2), a.Length));
        hooks.Add(("type-high-byte", With(a, 7, 1), a.Length));
        hooks.Add(("scan-high-byte", With(a, 11, 1), a.Length));
        hooks.Add(("other-scan", With(a, 10, 0x10), a.Length));
        hooks.Add(("short-reported", a, a.Length - 1));
        hooks.Add(("long-reported", a, a.Length + 1));
        hooks.Add(("short-buffer", a[..^1], a.Length));
        hooks.Add(("long-buffer", [.. a, 0], a.Length));
        hooks.Add(("zero", new byte[a.Length], a.Length));
        foreach ((string label, byte[] record, int reported) in hooks)
        {
            string decoded = RazerSnapTapDriverProtocol.TryDecodeHook(record, reported, out RazerSnapTapHookSnapshot? hook) && hook is not null
                ? $"{hook.HookType}:{hook.ScanCode:X2}" : "none";
            string purposes = hook is null ? "-" : string.Join(',', Purposes.Select(purpose =>
                $"{Bit(RazerSnapTapDriverProtocol.IsPurposeHook(hook, purpose))}{Bit(RazerSnapTapDriverProtocol.IsOwnedHook(hook, purpose))}"));
            text.Append($"hook|{label}|{Bytes(record)}|{reported:X}|{decoded}|{purposes}\n");
        }

        text.Append("# input|case|purpose|record|reported length|decoded:scan:down\n");
        var inputs = new List<(string, byte[], int)>();
        foreach (ushort scan in new ushort[] { 0x1E, 0x20, 0x3B, 0x58, 0x1F, 0x00 })
        {
            inputs.Add(($"down-{scan:X2}", Notification(2, 1, scan, 0), 0x130));
            inputs.Add(($"up-{scan:X2}", Notification(2, 1, scan, 1), 0x130));
        }
        inputs.Add(("flags-2", Notification(2, 1, 0x1E, 2), 0x130));
        inputs.Add(("flags-high", Notification(2, 1, 0x1E, 0x100), 0x130));
        inputs.Add(("kind-1", Notification(1, 1, 0x1E, 0), 0x130));
        inputs.Add(("kind-1-garbage", Notification(1, 7, 0x1E, 9), 0x130));
        inputs.Add(("kind-high", Notification(0x102, 1, 0x1E, 0), 0x130));
        inputs.Add(("mouse-type", Notification(2, 2, 0x1E, 0), 0x130));
        inputs.Add(("short-reported", Notification(2, 1, 0x1E, 0), 0x12F));
        inputs.Add(("long-reported", Notification(2, 1, 0x1E, 0), 0x131));
        inputs.Add(("short-buffer", Notification(2, 1, 0x1E, 0)[..^1], 0x130));
        inputs.Add(("long-buffer", [.. Notification(2, 1, 0x1E, 0), 5], 0x130));
        inputs.Add(("trailing-byte", With(Notification(2, 1, 0x1E, 0), 0x12F, 9), 0x130));
        inputs.Add(("scan-in-hook-field", With(Notification(2, 1, 0, 0), 10, 0x1E), 0x130));
        foreach ((string label, byte[] record, int reported) in inputs)
        {
            foreach (RazerKeyboardHookPurpose purpose in Purposes)
            {
                RazerSnapTapInputDecodeResult result = RazerSnapTapDriverProtocol.DecodeInput(
                    record, reported, out SnapTapKeyStroke stroke, purpose);
                string decoded = result == RazerSnapTapInputDecodeResult.Decoded
                    ? $"{result}:{stroke.ScanCode:X2}:{Bit(stroke.IsDown)}" : result.ToString();
                text.Append($"input|{label}|{purpose}|{Bytes(record)}|{reported:X}|{decoded}\n");
            }
        }
    }

    private static byte[] With(byte[] record, int offset, byte value)
    {
        byte[] copy = (byte[])record.Clone();
        copy[offset] = value;
        return copy;
    }

    private static byte[] Notification(uint kind, uint hookType, ushort scan, ushort flags)
    {
        byte[] record = new byte[RazerSnapTapDriverProtocol.NotificationLength];
        BinaryPrimitives.WriteUInt32LittleEndian(record.AsSpan(8), kind);
        BinaryPrimitives.WriteUInt32LittleEndian(record.AsSpan(16), hookType);
        BinaryPrimitives.WriteUInt16LittleEndian(record.AsSpan(22), scan);
        BinaryPrimitives.WriteUInt16LittleEndian(record.AsSpan(24), flags);
        return record;
    }

    // A baseline token: m<scan> a mouse record, k<scan> a keyboard record
    // with its key-up byte set, o<scan> the owned encoding, n<count> that many
    // mouse records with scans from 0x100. A script token: fail<call> throws
    // after the numbered transport call's side effect, defer-set<n> refuses
    // the nth set before submission, defer-enable refuses the enable,
    // stop-before<n> asks the session to stop before the nth set, ignore-set
    // and duplicate-set change what a set adds, add<read> and drop<read> add
    // a mouse record or drop the first baseline record before the numbered
    // read returns, close-fails throws on close, record-fails<n> throws from
    // the ownership record of n hooks, start-twice and stop-first change the
    // call order.
    private static void RecordSession(StringBuilder text)
    {
        text.Append("# session|case|purpose|baseline|script|calls|stages|ownership records|start|state|stage|reason|submitted|deferred|owned|stop|state|closed|failure after stop\n");
        (string Case, RazerKeyboardHookPurpose Purpose, string Baseline, string Script)[] cases =
        [
            ("clean-snap", RazerKeyboardHookPurpose.SnapTap, "", ""),
            ("clean-row", RazerKeyboardHookPurpose.FunctionRow, "", ""),
            ("clean-combined", RazerKeyboardHookPurpose.Combined, "", ""),
            ("unrelated-kept", RazerKeyboardHookPurpose.SnapTap, "m1E,k10,m3B", ""),
            ("preexisting-owned", RazerKeyboardHookPurpose.SnapTap, "o1E", ""),
            ("preexisting-other-feature", RazerKeyboardHookPurpose.SnapTap, "o3B", ""),
            ("preexisting-released", RazerKeyboardHookPurpose.FunctionRow, "k20", ""),
            ("room-exact", RazerKeyboardHookPurpose.SnapTap, "n254", ""),
            ("room-short", RazerKeyboardHookPurpose.SnapTap, "n255", ""),
            ("room-combined", RazerKeyboardHookPurpose.Combined, "n243", ""),
            ("room-combined-short", RazerKeyboardHookPurpose.Combined, "n243,m1", ""),
            ("enumeration-over-bound", RazerKeyboardHookPurpose.SnapTap, "n257", ""),
            ("baseline-read-fails", RazerKeyboardHookPurpose.SnapTap, "", "fail1"),
            ("first-set-fails", RazerKeyboardHookPurpose.SnapTap, "", "fail2"),
            ("readback-fails", RazerKeyboardHookPurpose.SnapTap, "", "fail3"),
            ("second-set-fails", RazerKeyboardHookPurpose.SnapTap, "", "fail4"),
            ("enable-fails", RazerKeyboardHookPurpose.SnapTap, "", "fail6"),
            ("subscription-readback-fails", RazerKeyboardHookPurpose.SnapTap, "", "fail7"),
            ("set-ignored", RazerKeyboardHookPurpose.SnapTap, "", "ignore-set"),
            ("set-duplicated", RazerKeyboardHookPurpose.SnapTap, "", "duplicate-set"),
            ("unrelated-added-at-readback", RazerKeyboardHookPurpose.SnapTap, "m10", "add2"),
            ("baseline-dropped-at-readback", RazerKeyboardHookPurpose.SnapTap, "m10", "drop3"),
            ("unrelated-added-at-subscription", RazerKeyboardHookPurpose.FunctionRow, "", "add14"),
            ("first-set-deferred", RazerKeyboardHookPurpose.SnapTap, "", "defer-set1"),
            ("second-set-deferred", RazerKeyboardHookPurpose.Combined, "", "defer-set2"),
            ("enable-deferred", RazerKeyboardHookPurpose.SnapTap, "", "defer-enable"),
            ("stop-before-first", RazerKeyboardHookPurpose.SnapTap, "", "stop-before1"),
            ("stop-before-second", RazerKeyboardHookPurpose.SnapTap, "", "stop-before2"),
            ("record-fails-first", RazerKeyboardHookPurpose.SnapTap, "", "record-fails1"),
            ("record-fails-last", RazerKeyboardHookPurpose.SnapTap, "", "record-fails2"),
            ("record-fails-middle-combined", RazerKeyboardHookPurpose.Combined, "", "record-fails7"),
            ("record-fails-last-combined", RazerKeyboardHookPurpose.Combined, "", "record-fails14"),
            ("close-fails", RazerKeyboardHookPurpose.SnapTap, "", "close-fails"),
            ("close-fails-after-fault", RazerKeyboardHookPurpose.SnapTap, "", "fail6 close-fails"),
            ("start-twice", RazerKeyboardHookPurpose.SnapTap, "", "start-twice"),
            ("restart-after-fault", RazerKeyboardHookPurpose.SnapTap, "", "fail2 start-twice"),
            ("stop-before-start", RazerKeyboardHookPurpose.SnapTap, "", "stop-first"),
        ];
        foreach ((string label, RazerKeyboardHookPurpose purpose, string baseline, string script) in cases)
        {
            string[] tokens = script.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            var transport = new ScriptedTransport(tokens, purpose);
            transport.Table.AddRange(Baseline(baseline));
            var stages = new List<string>();
            var records = new List<string>();
            var session = new RazerSnapTapHookSession(transport, purpose,
                owned =>
                {
                    records.Add(owned.Count.ToString(null, null));
                    if (tokens.Contains($"record-fails{owned.Count}"))
                    {
                        throw new IOException("The ownership record failed.");
                    }
                },
                stages.Add,
                () => tokens.Contains($"stop-before{transport.Sets + 1}"));
            string stopFirst = "";
            if (tokens.Contains("stop-first"))
            {
                stopFirst = $"{Bit(session.Stop())}:{session.State}:";
            }
            bool started = session.Start();
            if (tokens.Contains("start-twice"))
            {
                started = session.Start() && started;
            }
            string owned = string.Join(',', session.OwnedHooks.Select(record =>
                BinaryPrimitives.ReadUInt16LittleEndian(record.AsSpan(10)).ToString("X2", null)));
            string start = $"{stopFirst}{Bit(started)}|{session.State}|{session.Failure?.Stage ?? "-"}|{session.Failure?.Reason ?? "-"}|{Bit(session.FailureMayHaveSubmitted)}|{Bit(session.SubscriptionDeferred)}|{owned}";
            bool stopped = session.Stop();
            text.Append($"session|{label}|{purpose}|{baseline}|{script}|{string.Join(',', transport.Calls)}|{string.Join(',', stages)}|{string.Join(',', records)}|{start}|{Bit(stopped)}|{session.State}|{Bit(session.SubscriptionClosed)}|{Outcome(session.Failure)}\n");
        }
    }

    private static string Outcome(OpenBlade.Contracts.DiagnosticFailure? failure) => failure is null ? "-"
        : $"{failure.Stage}:{failure.Reason}:{Bit(failure.MayHaveSubmitted)}:{failure.Cause?.Stage ?? "-"}";

    private static IEnumerable<byte[]> Baseline(string spec)
    {
        foreach (string token in spec.Split(',', StringSplitOptions.RemoveEmptyEntries))
        {
            if (token[0] == 'n')
            {
                for (int index = 0; index < int.Parse(token[1..], null); index++)
                {
                    yield return Mouse((ushort)(0x100 + index));
                }
                continue;
            }
            ushort scan = ushort.Parse(token[1..], System.Globalization.NumberStyles.HexNumber, null);
            yield return token[0] switch
            {
                'm' => Mouse(scan),
                'k' => Released(scan),
                'o' => RazerSnapTapDriverProtocol.EncodeHook(scan, RazerKeyboardHookPurpose.Combined),
                _ => throw new ArgumentOutOfRangeException(nameof(spec)),
            };
        }
    }

    private static byte[] Released(ushort scan)
    {
        byte[] record = new byte[RazerSnapTapDriverProtocol.HookRecordLength];
        BinaryPrimitives.WriteUInt32LittleEndian(record.AsSpan(4), 1);
        BinaryPrimitives.WriteUInt16LittleEndian(record.AsSpan(10), scan);
        record[12] = 1;
        return record;
    }

    private static byte[] Mouse(ushort scan)
    {
        byte[] record = new byte[RazerSnapTapDriverProtocol.HookRecordLength];
        BinaryPrimitives.WriteUInt32LittleEndian(record.AsSpan(4), 2);
        BinaryPrimitives.WriteUInt16LittleEndian(record.AsSpan(10), scan);
        return record;
    }

    private sealed class ScriptedTransport(string[] script, RazerKeyboardHookPurpose purpose) : IRazerSnapTapHookTransport
    {
        internal List<byte[]> Table { get; } = [];
        internal List<string> Calls { get; } = [];
        internal int Sets { get; private set; }
        private int reads;

        public IReadOnlyList<byte[]> ReadHooks()
        {
            reads++;
            if (script.Contains($"add{reads}"))
            {
                Table.Add(Mouse(0x10));
            }
            if (script.Contains($"drop{reads}"))
            {
                Table.RemoveAt(0);
            }
            Record("read");
            return Table.Select(record => (byte[])record.Clone()).ToArray();
        }

        public void SetHook(byte[] hook)
        {
            Sets++;
            if (script.Contains($"defer-set{Sets}"))
            {
                Calls.Add("defer");
                throw new KeyboardSubmissionDeferredException();
            }
            Assert.True(RazerSnapTapDriverProtocol.TryDecodeHook(hook, hook.Length, out var snapshot)
                && RazerSnapTapDriverProtocol.IsOwnedHook(snapshot!, purpose));
            if (!script.Contains("ignore-set"))
            {
                Table.Add((byte[])hook.Clone());
                if (script.Contains("duplicate-set"))
                {
                    Table.Add((byte[])hook.Clone());
                }
            }
            Record($"set:{BinaryPrimitives.ReadUInt16LittleEndian(hook.AsSpan(10)):X2}");
        }

        public void ClearHook(byte[] hook) => throw new InvalidOperationException("The session never clears.");

        public void SetHookEnabled(bool enabled)
        {
            Assert.True(enabled);
            if (script.Contains("defer-enable"))
            {
                Calls.Add("defer");
                throw new KeyboardSubmissionDeferredException();
            }
            Record("enable");
        }

        public void CloseSubscription()
        {
            Calls.Add("close");
            if (script.Contains("close-fails"))
            {
                throw new IOException("Injected close failure.");
            }
        }

        private void Record(string call)
        {
            Calls.Add(call);
            if (script.Contains($"fail{Calls.Count}"))
            {
                throw new IOException("Injected transport failure after possible submission.");
            }
        }
    }

    // admission|case|snapshot|failure|path|identity token
    private static void RecordAdmission(StringBuilder text)
    {
        text.Append("# admission|case|snapshot|failure|path|identity token\n");
        var cases = new List<(string, Snapshot)>();
        foreach (RazerSnapTapDriverProfile profile in RazerSnapTapDriverProfiles.All)
        {
            cases.Add(($"clean-{profile.ProductId}", Clean(profile)));
        }
        RazerSnapTapDriverProfile blade = RazerSnapTapDriverProfiles.All[0];
        RazerSnapTapDriverProfile other = RazerSnapTapDriverProfiles.All[1];
        Snapshot clean = Clean(blade);
        Evidence missing = new(false, false, null);
        Evidence rejected = new(true, false, null);
        Control control = clean.Controls[0];
        Keyboard keyboard = clean.Keyboards[0];
        cases.AddRange(
        [
            ("bios-lowercase", clean with { BiosManufacturer = "razer" }),
            ("product-mismatch", clean with { SystemProduct = other.ProductName }),
            ("unknown-product", clean with { BiosProduct = "Blade 15 - RZ09-0369", SystemProduct = "Blade 15 - RZ09-0369" }),
            ("null-identity", clean with { BiosManufacturer = null, SystemManufacturer = null }),
            ("unsupported-before-console", clean with { BiosManufacturer = "razer", ActiveConsole = false }),
            ("inactive-console", clean with { ActiveConsole = false, Complete = false, Competing = true }),
            ("incomplete-observation", clean with { Complete = false, Competing = true, Common = missing }),
            ("competing-controller", clean with { Competing = true, Common = missing, Device = missing }),
            ("both-missing", clean with { Common = missing, Device = missing }),
            ("common-missing", clean with { Common = missing }),
            ("device-missing", clean with { Device = missing }),
            ("missing-no-keyboard", clean with { Common = missing, Keyboards = [] }),
            ("missing-empty-container", clean with { Common = missing, Keyboards = [keyboard with { Container = Guid.Empty }] }),
            ("missing-two-keyboards", clean with { Common = missing, Keyboards = [keyboard, keyboard] }),
            ("missing-no-ancestor", clean with { Common = missing, Keyboards = [keyboard with { Ancestors = [@"USB\ROOT_HUB30\4&1"] }] }),
            ("missing-lowercase-keyboard", clean with { Common = missing, Keyboards = [keyboard with { Instance = keyboard.Instance.ToLowerInvariant(), Ancestors = [.. keyboard.Ancestors.Select(value => value.ToLowerInvariant())] }] }),
            ("missing-other-filter", clean with { Device = missing, Keyboards = [keyboard with { Filters = ["kbdclass", "other"] }] }),
            ("missing-with-untrusted", clean with { Common = missing, Device = rejected }),
            ("untrusted-with-missing", clean with { Common = rejected, Device = missing }),
            ("common-untrusted", clean with { Common = rejected }),
            ("device-untrusted", clean with { Device = rejected }),
            ("trusted-without-identity", clean with { Common = new(true, true, null) }),
            ("trusted-blank-identity", clean with { Device = new(true, true, " \t") }),
            ("installed-untrusted-with-identity", clean with { Common = new(true, false, "COMMON") }),
            ("uninstalled-trusted-with-identity", clean with { Common = new(false, true, "COMMON") }),
            ("uninstalled-trusted-no-keyboard", clean with { Common = new(false, true, "COMMON"), Keyboards = [] }),
            ("no-control", clean with { Controls = [] }),
            ("two-controls", clean with { Controls = [control, control with { Path = control.Path + "2" }] }),
            ("control-empty-container", clean with { Controls = [control with { Container = Guid.Empty }] }),
            ("control-lowercase", clean with { Controls = [control with { Instance = control.Instance.ToLowerInvariant(), Ancestors = [.. control.Ancestors.Select(value => value.ToLowerInvariant())] }] }),
            ("control-service-case", clean with { Controls = [control with { Service = "rzcommon" }] }),
            ("control-service-other", clean with { Controls = [control with { Service = "RzDev_02e0" }] }),
            ("control-no-ancestor", clean with { Controls = [control with { Ancestors = [@"USB\VID_1532&PID_02E0\5&1"] }] }),
            ("control-other-model", clean with { Controls = [control with { Instance = other.ControlInstancePrefix + "1", Ancestors = [other.ControlAncestorPrefix + "6&2"] }] }),
            ("control-other-instance", clean with { Controls = [control with { Instance = other.ControlInstancePrefix + "1" }] }),
            ("control-blank-path", clean with { Controls = [control with { Path = "  " }] }),
            ("control-second-unmatched", clean with { Controls = [control with { Service = "x" }, control] }),
            ("keyboard-other-container", clean with { Keyboards = [keyboard with { Container = Guid.Parse("00000000-0000-0000-0000-000000000001") }] }),
            ("keyboard-two-filters", clean with { Keyboards = [keyboard with { Filters = [blade.DeviceService, blade.DeviceService] }] }),
            ("keyboard-no-filter", clean with { Keyboards = [keyboard with { Filters = [] }] }),
            ("keyboard-filter-case", clean with { Keyboards = [keyboard with { Filters = [blade.DeviceService.ToUpperInvariant()] }] }),
            ("keyboard-other-filter", clean with { Keyboards = [keyboard with { Filters = [other.DeviceService] }] }),
            ("keyboard-no-ancestor", clean with { Keyboards = [keyboard with { Ancestors = [blade.ControlAncestorPrefix + "7&1"] }] }),
            ("keyboard-col02", clean with { Keyboards = [keyboard with { Instance = $@"HID\VID_1532&PID_{blade.ProductId}&MI_01&COL02\8&1" }] }),
            ("keyboard-two", clean with { Keyboards = [keyboard, keyboard with { Instance = keyboard.Instance + "2" }] }),
            ("keyboard-second-unmatched", clean with { Keyboards = [keyboard with { Filters = [] }, keyboard] }),
            ("identity-case", clean with
            {
                Controls = [control with { Path = @"\\?\rzcontrol#vid_1532&pid_02e0&mi_00#ß-ı-é{e3be005d}", Instance = control.Instance.ToLowerInvariant() + "ſ" }],
                Keyboards = [keyboard with { Instance = keyboard.Instance.ToLowerInvariant() }],
            }),
            ("identity-container", clean with
            {
                Controls = [control with { Container = Guid.Parse("ABCDEF01-2345-6789-ABCD-EF0123456789") }],
                Keyboards = [keyboard with { Container = Guid.Parse("abcdef01-2345-6789-abcd-ef0123456789") }],
            }),
        ]);
        foreach ((string label, Snapshot snapshot) in cases)
        {
            RazerSnapTapAdmissionFailure failure = RazerSnapTapDriverAdmission.Evaluate(snapshot.Managed(), out RazerSnapTapDriverEndpoint endpoint);
            string json = JsonSerializer.Serialize(snapshot);
            Assert.DoesNotContain('|', json);
            text.Append($"admission|{label}|{json}|{failure}|{endpoint?.Path ?? "-"}|{endpoint?.IdentityToken ?? "-"}\n");
        }
    }

    private static Snapshot Clean(RazerSnapTapDriverProfile profile)
    {
        Guid container = Guid.Parse("6c5a7b1e-0f3d-4e2a-9b8c-1d2e3f405162");
        return new Snapshot("Razer", profile.ProductName, "Razer", profile.ProductName,
            new Evidence(true, true, "RZCOMMON-" + profile.ProductId), new Evidence(true, true, "RZDEV-" + profile.ProductId),
            [new Control($@"\\?\RZCONTROL#VID_1532&PID_{profile.ProductId}&MI_00#9&1#{{e3be005d-d130-4910-88ff-09ae02f680e9}}",
                profile.ControlInstancePrefix + "9&1", "RzCommon", container,
                [profile.ControlAncestorPrefix + "6&1", @"USB\ROOT_HUB30\4&1"])],
            [new Keyboard(profile.KeyboardInstancePrefix + "8&1", [profile.DeviceService], container,
                [profile.KeyboardAncestorPrefix + "6&2", @"USB\ROOT_HUB30\4&1"])],
            false, true, true);
    }

    private sealed record Evidence(bool Installed, bool Trusted, string? Identity)
    {
        internal RazerDriverApiPackageEvidence Managed() => new(Installed, Trusted, Identity);
    }

    private sealed record Control(string Path, string Instance, string Service, Guid Container, string[] Ancestors);

    private sealed record Keyboard(string Instance, string[] Filters, Guid Container, string[] Ancestors);

    private sealed record Snapshot(
        string? BiosManufacturer, string? BiosProduct, string? SystemManufacturer, string? SystemProduct,
        Evidence Common, Evidence Device, Control[] Controls, Keyboard[] Keyboards,
        bool Competing, bool Complete, bool ActiveConsole)
    {
        internal RazerSnapTapDriverSnapshot Managed() => new(
            BiosManufacturer, BiosProduct, SystemManufacturer, SystemProduct, Common.Managed(), Device.Managed(),
            [.. Controls.Select(control => new RazerSnapTapControlDevice(
                control.Path, control.Instance, control.Service, control.Container, control.Ancestors))],
            [.. Keyboards.Select(keyboard => new RazerSnapTapKeyboardDevice(
                keyboard.Instance, keyboard.Filters, keyboard.Container, keyboard.Ancestors))],
            Competing, Complete, ActiveConsole);
    }

    private static string Bit(bool value) => value ? "1" : "0";
}
