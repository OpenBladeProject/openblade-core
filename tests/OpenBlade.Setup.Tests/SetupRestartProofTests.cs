using System.Globalization;
using Microsoft.Win32;
using OpenBlade.Platform;

namespace OpenBlade.Setup.Tests;

public sealed class SetupRestartProofTests
{
    private sealed record Signs(string Boot, string? Mark) : ISetupRestartSigns
    {
        public string ReadBoot() => Boot;
        public string? ReadMark() => Mark;
        public void SetMark(string value) => throw new NotSupportedException();
        public void ClearMark() => throw new NotSupportedException();
    }

    [Theory]
    [InlineData("later", null, true)]
    [InlineData("later", "id", false)]
    [InlineData("later", "", false)]
    [InlineData("before", null, false)]
    [InlineData("before", "id", false)]
    public void BothSignsHaveToShowTheRestart(string boot, string? mark, bool restarted) =>
        Assert.Equal(restarted, new Signs(boot, mark).HasRestartedSince("before"));

    [Fact]
    public void TheMarkIsAKeyThatWindowsKeepsOnlyInMemory()
    {
        string path = @"Software\OpenBlade.Setup.Tests." + Guid.NewGuid().ToString("N");
        var signs = new WindowsSetupRestartSigns(RegistryHive.CurrentUser, path);
        try
        {
            Assert.Null(signs.ReadMark());
            signs.SetMark("one");
            signs.SetMark("two");
            Assert.Equal("two", signs.ReadMark());
            using RegistryKey user = RegistryKey.OpenBaseKey(RegistryHive.CurrentUser, RegistryView.Registry64);
            using RegistryKey key = user.OpenSubKey(path, writable: true)!;
            // Windows refuses a key that stays below one that does not.
            Assert.ThrowsAny<IOException>(() => key.CreateSubKey("stays"));
        }
        finally { signs.ClearMark(); }
        Assert.Null(signs.ReadMark());
    }

    [Fact]
    public void TheStartOfWindowsReadsTheSameTwice()
    {
        string boot = WindowsBootIdentity.Read();
        Assert.Equal(boot, new WindowsSetupRestartSigns().ReadBoot());
        Assert.Equal(boot, DateTime.ParseExact(boot, "O", CultureInfo.InvariantCulture, DateTimeStyles.RoundtripKind).ToString("O", CultureInfo.InvariantCulture));
        Assert.EndsWith("Z", boot, StringComparison.Ordinal);
    }
}
