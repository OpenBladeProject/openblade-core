using System.Runtime.InteropServices;
using System.Text.Json;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Setup.Tests;

public sealed class SetupSwitchFromManagedTests : IDisposable
{
    internal const string Pending = "HyperBoost has a saved setting that was not restored. Connect the charger, open OpenBlade, choose Retry saved setting, then run this installer again. If Retry saved setting doesn't work, restart the computer, turn HyperBoost off, and try again.";
    internal const string NotOff = "OpenBlade could not confirm that HyperBoost is off. Close Razer Synapse and other fan or performance software, turn HyperBoost off in OpenBlade, then run this installer again. If HyperBoost can't be turned off, restart the computer and try again.";
    internal const string LaptopControl = "OpenBlade has not confirmed an earlier change to a laptop control. Open OpenBlade, wait until its controls are available, then run this installer again.";
    internal const string EarlierSettings = "OpenBlade has not moved the settings of an earlier version yet. Sign in to the account that installed OpenBlade, start OpenBlade once, then run this installer again.";
    internal const string Invalid = "OpenBlade could not read its saved data (hyperboost-ownership.json). Run this installer again. If this happens again, open OpenBlade, select Export diagnostics in About, then Report a problem and attach the file.";
    internal const string InvalidLaptopControl = "OpenBlade could not read its saved data (laptop-control-pending.json). Run this installer again. If this happens again, open OpenBlade, select Export diagnostics in About, then Report a problem and attach the file.";
    internal const string NothingChanged = " Nothing was changed.";
    private const int OwnedConfirmed = 1, RestorePending = 2, Relinquished = 3;

    private readonly NativeFixtureRoots fixtures = new();
    private readonly WindowsNativeEpochFiles folder = WindowsNativeEpochFiles.CreatePrivateFixture();
    public void Dispose() { folder.Dispose(); fixtures.Dispose(); }

    private const string Owner = "S-1-5-21-111-222-333-1001", Other = "S-1-5-21-111-222-333-1002";
    private string RecordFile => Path.Combine(folder.Root, "hyperboost-ownership.json");
    // A disposed fixture only lets go of its handles and can be read again.
    private SetupSwitchFromManaged Open(SetupOwnerAccount? accounts = null) =>
        new(folder.Root, root => { Assert.Equal(folder.Root, root); return folder; }, accounts ?? Accounts(lookup: 122));
    private static SetupOwnerAccount Accounts(int lookup, bool profile = false, string computer = "S-1-5-21-111-222-333") =>
        new(() => new(computer), account => { Assert.Equal(Owner, account.Value); return lookup; }, account => { Assert.Equal(Owner, account.Value); return profile; });

    // What the managed Service's store and the native reader say to the same
    // documents (NativeHyperBoostJournalVectorsTests and its Rust replay).
    internal static JsonElement[] Rows()
    {
        using var vectors = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "hyperboost-journal-vectors.json")));
        return [.. vectors.RootElement.GetProperty("rows").Clone().EnumerateArray()];
    }
    internal static byte[] Document(string name) =>
        System.Text.Encoding.UTF8.GetBytes(Rows().Single(row => row.GetProperty("name").GetString() == name).GetProperty("document").GetString()!);

    [Fact]
    public void EachRecordedDocumentIsJudgedAsTheServicesReadIt()
    {
        var rows = Rows();
        Assert.Equal(54, rows.Length);
        foreach (var row in rows)
        {
            string name = row.GetProperty("name").GetString()!;
            byte[] document = System.Text.Encoding.UTF8.GetBytes(row.GetProperty("document").GetString()!);
            int? state = row.GetProperty("managedState") is { ValueKind: JsonValueKind.Number } value ? value.GetInt32() : null;
            File.WriteAllBytes(RecordFile, document);

            string? before = state is Relinquished or OwnedConfirmed ? null : (state is null ? Invalid : state is RestorePending ? Pending : NotOff) + NothingChanged;
            Assert.True(before == Open().DescribeRefusalBeforeStop(), name);
            string? after = row.GetProperty("setupAccepts").GetBoolean() ? null : state is null or Relinquished ? Invalid : state is RestorePending ? Pending : NotOff;
            Assert.True(after == Record.Exception(Open().RequireFinishedAfterStop)?.Message, name);
            Assert.Equal(document, File.ReadAllBytes(RecordFile));
        }
    }

    [Fact]
    public void NoRecordAndNoDataFolderHaveNothingToFinish()
    {
        Assert.Null(Open().DescribeRefusalBeforeStop());
        Open().RequireFinishedAfterStop();

        var missing = new SetupSwitchFromManaged(Path.Combine(folder.Root, "missing"), _ => throw new InvalidOperationException("There is no folder to open."), Accounts(lookup: 122));
        Assert.Null(missing.DescribeRefusalBeforeStop());
        missing.RequireFinishedAfterStop();
    }

    // A record that cannot be read is never taken for an absent or finished one.
    [Theory]
    [InlineData("empty")]
    [InlineData("oversized")]
    [InlineData("folder")]
    [InlineData("in-use")]
    [InlineData("linked")]
    public void ARecordThatCannotBeReadIsRefused(string fault)
    {
        byte[] finished = Document("written/balanced");
        using FileStream? held = fault == "in-use" ? new(RecordFile, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.None) : null;
        switch (fault)
        {
            case "empty": File.WriteAllBytes(RecordFile, []); break;
            case "oversized": File.WriteAllBytes(RecordFile, [.. finished, .. Enumerable.Repeat((byte)' ', 16384)]); break;
            case "folder": Directory.CreateDirectory(RecordFile); break;
            case "in-use": held!.Write(finished); held.Flush(); break;
            case "linked":
                File.WriteAllBytes(RecordFile, finished);
                Assert.True(CreateHardLinkW(Path.Combine(folder.Root, "second-name.json"), RecordFile, 0));
                break;
        }
        var record = Open();

        Assert.Equal(Invalid + NothingChanged, record.DescribeRefusalBeforeStop());
        var refusal = Assert.Throws<InvalidOperationException>(record.RequireFinishedAfterStop);
        Assert.Equal(Invalid, refusal.Message);
        Assert.NotNull(refusal.InnerException);
    }

    // Others may change the folder, so nothing in it counts.
    [Fact]
    public void ADataFolderThatIsNotProtectedIsRefused()
    {
        var record = new SetupSwitchFromManaged(folder.Root, _ => throw new UnauthorizedAccessException("others may change it"), Accounts(lookup: 122));
        string expected = $"OpenBlade could not open its data folder ({folder.Root}). Run this installer again. If this happens again, open OpenBlade, select Export diagnostics in About, then Report a problem and attach the file.";
        Assert.Equal(expected + NothingChanged, record.DescribeRefusalBeforeStop());
        Assert.Equal(expected, Assert.Throws<InvalidOperationException>(record.RequireFinishedAfterStop).Message);
    }

    // The managed Service confirms a laptop control by reading it back. The
    // microphone light has no reading, so it is never waited for.
    [Theory]
    [InlineData("Gaming mode, unconfirmed", LaptopControl)]
    [InlineData("Gaming mode, settled", null)]
    [InlineData("microphone light", null)]
    [InlineData("no entries", null)]
    [InlineData("other version", InvalidLaptopControl)]
    [InlineData("not a record", InvalidLaptopControl)]
    [InlineData("empty", InvalidLaptopControl)]
    [InlineData("in use", InvalidLaptopControl)]
    public void ALaptopControlIsConfirmedBeforeTheSwitchAndAfterTheStop(string record, string? refusal)
    {
        string path = Path.Combine(folder.Root, "laptop-control-pending.json");
        File.WriteAllBytes(path, LaptopControlRecord(record));
        using var held = record == "in use" ? new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None) : null;
        Assert.Equal(refusal is null ? null : refusal + NothingChanged, Open().DescribeRefusalBeforeStop());
        Assert.Equal(refusal, Record.Exception(Open().RequireFinishedAfterStop)?.Message);
        // HyperBoost comes first, and a finished one does not hide the laptop control.
        File.WriteAllBytes(RecordFile, Document("written/balanced"));
        Assert.Equal(refusal, Record.Exception(Open().RequireFinishedAfterStop)?.Message);
        File.WriteAllBytes(RecordFile, Document("state/restore-pending"));
        Assert.Equal(Pending, Record.Exception(Open().RequireFinishedAfterStop)?.Message);
    }

    internal static byte[] LaptopControlRecord(string record)
    {
        object Entry(ApplyOneShotLaptopControl requested, bool unconfirmed) => new { Requested = requested, ReconciliationRequired = unconfirmed };
        object[] entries = record switch
        {
            "Gaming mode, settled" => [Entry(new(OneShotLaptopControl.GamingMode, Enabled: true), false)],
            "microphone light" => [Entry(new(OneShotLaptopControl.MicrophoneMuteIndicator, Enabled: true), true)],
            "no entries" => [],
            _ => [Entry(new(OneShotLaptopControl.GamingMode, Enabled: true), true)],
        };
        return record switch
        {
            "not a record" => "{}"u8.ToArray(),
            "empty" => [],
            _ => JsonSerializer.SerializeToUtf8Bytes(new { Version = record == "other version" ? 2 : 1, Machine = "PC", Identity = "laptop", Entries = entries }),
        };
    }

    // Any of the old files is enough. The stop moves nothing, so only the
    // first check asks.
    [Theory]
    [InlineData("profiles.json")]
    [InlineData("battery-preferences.json")]
    [InlineData("battery-configuration.commit.json")]
    [InlineData("manual-overrides.json")]
    public void SettingsOfASingleUserReleaseAreMovedBeforeTheSwitch(string document)
    {
        string users = Path.Combine(folder.Root, "users"), owner = Path.Combine(users, Owner), other = Path.Combine(users, Other);
        File.WriteAllText(Path.Combine(folder.Root, document), "{}");
        // Without a recorded owner the managed Service moves nothing.
        Assert.Null(Open().DescribeRefusalBeforeStop());
        File.WriteAllText(Path.Combine(folder.Root, "authorized-user.sid"), "no account");
        Assert.Null(Open().DescribeRefusalBeforeStop());

        File.WriteAllText(Path.Combine(folder.Root, "authorized-user.sid"), "\uFEFF" + Owner.ToLowerInvariant() + "\r\n");
        Assert.Equal(EarlierSettings + NothingChanged, Open().DescribeRefusalBeforeStop());
        Open().RequireFinishedAfterStop();
        // Without old files there is nothing to move.
        File.Move(Path.Combine(folder.Root, document), Path.Combine(folder.Root, "other.json"));
        Assert.Null(Open().DescribeRefusalBeforeStop());
        File.Move(Path.Combine(folder.Root, "other.json"), Path.Combine(folder.Root, document));
        // A folder that an interrupted start left empty, and another account's settings.
        Directory.CreateDirectory(owner);
        Directory.CreateDirectory(other);
        File.WriteAllText(Path.Combine(other, "profiles.json"), "{}");
        File.WriteAllText(Path.Combine(other, ".legacy-migration-complete"), "migrated");
        // Overrides alone are not the settings a start writes.
        File.WriteAllText(Path.Combine(owner, "manual-overrides.json"), "{}");
        Assert.Equal(EarlierSettings + NothingChanged, Open().DescribeRefusalBeforeStop());

        // The owner's own settings are never replaced by the old ones.
        File.WriteAllText(Path.Combine(owner, "profiles.json"), "{}");
        Assert.Null(Open().DescribeRefusalBeforeStop());
        File.Delete(Path.Combine(owner, "profiles.json"));
        Assert.NotNull(Open().DescribeRefusalBeforeStop());

        // The marker says that they were moved. The old files stay where they are.
        File.WriteAllText(Path.Combine(owner, ".legacy-migration-complete"), "migrated");
        Assert.Null(Open().DescribeRefusalBeforeStop());
        Assert.True(File.Exists(Path.Combine(folder.Root, document)));
    }

    // A deleted account never starts OpenBlade again, so nothing can move its
    // settings. An account that was created anew has another SID.
    [Theory]
    [InlineData("deleted", false)]
    [InlineData("created anew", false)]
    [InlineData("known", true)]
    [InlineData("profile left behind", true)]
    [InlineData("of a domain", true)]
    [InlineData("domain not reachable", true)]
    [InlineData("lookup refused", true)]
    [InlineData("computer not read", true)]
    [InlineData("profile not read", true)]
    public void OnlyADeletedAccountHasNothingToMove(string account, bool refused)
    {
        var accounts = account switch
        {
            "known" => Accounts(lookup: 122),
            "profile left behind" => Accounts(SetupOwnerAccount.ErrorNoneMapped, profile: true),
            "of a domain" => Accounts(SetupOwnerAccount.ErrorNoneMapped, computer: "S-1-5-21-444-555-666"),
            "domain not reachable" => Accounts(lookup: 1789),
            "lookup refused" => Accounts(lookup: 5),
            "computer not read" => Accounts(SetupOwnerAccount.ErrorNoneMapped) with { ComputerSid = () => throw new System.ComponentModel.Win32Exception(5) },
            "profile not read" => Accounts(SetupOwnerAccount.ErrorNoneMapped) with { HasProfile = _ => throw new System.Security.SecurityException() },
            _ => Accounts(SetupOwnerAccount.ErrorNoneMapped),
        };
        File.WriteAllText(Path.Combine(folder.Root, "profiles.json"), "{}");
        File.WriteAllText(Path.Combine(folder.Root, "authorized-user.sid"), Owner);
        if (account == "created anew")
        {
            string users = Path.Combine(folder.Root, "users", Other);
            Directory.CreateDirectory(users);
            File.WriteAllText(Path.Combine(users, "profiles.json"), "{}");
        }
        Assert.Equal(refused ? EarlierSettings + NothingChanged : null, Open(accounts).DescribeRefusalBeforeStop());
    }

    // Windows' own answers. Nothing is created or changed.
    [Fact]
    public void WindowsTellsADeletedAccountFromOneItKnowsOrCannotLookUp()
    {
        var windows = SetupOwnerAccount.Windows;
        var computer = windows.ComputerSid();
        using var identity = System.Security.Principal.WindowsIdentity.GetCurrent();
        var user = identity.User!;
        Assert.NotEqual(SetupOwnerAccount.ErrorNoneMapped, windows.LookupError(user));
        Assert.False(windows.WasDeleted(user));
        Assert.NotEqual(SetupOwnerAccount.ErrorNoneMapped, windows.LookupError(new(computer + "-500")));
        // No account of this computer has this number, and Windows never reuses one.
        Assert.True(windows.WasDeleted(new(computer + "-3999999999")));
        Assert.False(windows.WasDeleted(new(Owner)));
        using var profiles = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList")!;
        Assert.True(windows.HasProfile(new(profiles.GetSubKeyNames().First(name => name.StartsWith("S-1-5-", StringComparison.Ordinal)))));
    }

    [Fact]
    public void AnOwnerThatCannotBeReadIsRefused()
    {
        File.WriteAllText(Path.Combine(folder.Root, "profiles.json"), "{}");
        using var held = new FileStream(Path.Combine(folder.Root, "authorized-user.sid"), FileMode.CreateNew, FileAccess.ReadWrite, FileShare.None);
        Assert.Equal("OpenBlade could not read its saved data (authorized-user.sid). Run this installer again. If this happens again, open OpenBlade, select Export diagnostics in About, then Report a problem and attach the file." + NothingChanged, Open().DescribeRefusalBeforeStop());
    }

    [Theory]
    [InlineData("ru-RU", " Изменения не вносились.")]
    [InlineData("zh-CN", "。未进行任何更改。")]
    public void TheRefusalIsWhollyInTheUsersLanguage(string language, string end)
    {
        using var culture = new CultureScope(language);
        File.WriteAllBytes(RecordFile, Document("state/restore-pending"));
        string refusal = Open().DescribeRefusalBeforeStop()!;
        Assert.EndsWith(end, refusal, StringComparison.Ordinal);
        Assert.DoesNotContain("installer", refusal, StringComparison.Ordinal);
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CreateHardLinkW(string link, string existing, nint attributes);
}
