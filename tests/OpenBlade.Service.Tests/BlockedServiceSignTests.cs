using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
using OpenBlade.NativeCustody;

namespace OpenBlade.Service.Tests;

// Setup recognizes a blocked Service of any version by this object, so its name
// and its owner are a contract between versions. The tests do not run as
// LocalSystem. Where a sign has to exist, the current user is its owner.
public sealed class BlockedServiceSignTests
{
    private static readonly SecurityIdentifier LocalSystem = new(WellKnownSidType.LocalSystemSid, null);
    private static readonly SecurityIdentifier User = WindowsIdentity.GetCurrent().User!;
    // No process of Windows has such an ID.
    private readonly int process = -Random.Shared.Next(1, int.MaxValue);

    [Fact]
    public void ItsNameStaysTheSameInEveryVersion() =>
        Assert.Equal(@"Global\OpenBlade.Service.Blocked.4711", BlockedServiceSign.Name(4711));

    [Fact]
    public void ItIsShownForOneProcessAndOnlyWhileItIsHeld()
    {
        Assert.False(BlockedServiceSign.IsShownBy(process, User));

        using (IDisposable? sign = BlockedServiceSign.Show(process, User, out string? failure))
        {
            Assert.NotNull(sign);
            Assert.Null(failure);
            Assert.True(BlockedServiceSign.IsShownBy(process, User));
            Assert.False(BlockedServiceSign.IsShownBy(process - 1, User));
        }

        Assert.False(BlockedServiceSign.IsShownBy(process, User));
    }

    // Any user can create an object of that name.
    [Fact]
    public void OneThatLocalSystemDoesNotOwnProvesNothing()
    {
        using IDisposable? sign = BlockedServiceSign.Show(process, User, out _);

        Assert.NotNull(sign);
        using var log = new Log(BlockedServiceSign.Name(process));
        using var nothing = new Log(BlockedServiceSign.Name(process - 1));
        Assert.False(BlockedServiceSign.IsShownBy(process - 1));
        Assert.Empty(nothing.Lines);
        Assert.False(BlockedServiceSign.IsShownBy(process));
        // Setup's log takes every trace, so whoever reads it finds the program.
        Assert.Contains("owner " + User.Value, Assert.Single(log.Lines), StringComparison.Ordinal);
        Assert.True(BlockedServiceSign.IsShownBy(process, User));
        Assert.Single(log.Lines);
    }

    // Seen from outside: the product looks for its own process first. A name that
    // is taken is reported before Windows judges the owner.
    [Fact]
    public void TheProductShowsItsOwnProcess()
    {
        using var taken = new Squatter(BlockedServiceSign.Name(Environment.ProcessId), "D:P(A;;GA;;;WD)");

        Assert.Null(BlockedServiceSign.Show(out string? failure));

        Assert.StartsWith("Win32 error 183: ", failure, StringComparison.Ordinal);
    }

    // Setup reads the owner. Nobody but the owner can do more with it.
    [Fact]
    public void ItLetsAdministratorsReadItsOwnerAndNothingElse()
    {
        using IDisposable? sign = BlockedServiceSign.Show(process, User, out _);

        RawSecurityDescriptor descriptor = BlockedServiceSign.Describe(Assert.IsType<SafeWaitHandle>(sign), AccessControlSections.Owner | AccessControlSections.Access);

        Assert.Equal(User, descriptor.Owner);
        Assert.True(descriptor.ControlFlags.HasFlag(ControlFlags.DiscretionaryAclProtected));
        const int readControl = 0x20000, eventAllAccess = 0x1F0003;
        Assert.Equal(new HashSet<(SecurityIdentifier, int, AceQualifier)>(
            [(User, eventAllAccess, AceQualifier.AccessAllowed), (new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null), readControl, AceQualifier.AccessAllowed)]),
            descriptor.DiscretionaryAcl!.Cast<CommonAce>().Select(ace => (ace.SecurityIdentifier, ace.AccessMask, ace.AceQualifier)).ToHashSet());
    }

    // Someone else has the name, open to everyone or to nobody. It is not taken
    // over, and that is reported instead of thrown: the Service runs without it.
    [Theory]
    [InlineData("D:P(A;;GA;;;WD)")]
    [InlineData("D:P(A;;0x100000;;;OW)")]
    public void ANameThatIsTakenIsNotUsed(string access)
    {
        using var taken = new Squatter(BlockedServiceSign.Name(process), access);

        Assert.Null(BlockedServiceSign.Show(process, User, out string? failure));

        Assert.StartsWith(access.EndsWith("OW)", StringComparison.Ordinal) ? "Win32 error 5: " : "Win32 error 183: ", failure, StringComparison.Ordinal);
        using var log = new Log(BlockedServiceSign.Name(process));
        Assert.False(BlockedServiceSign.IsShownBy(process));
        Assert.Single(log.Lines);
    }

    // Only LocalSystem can name itself as the owner, so nobody else shows a sign.
    [Fact]
    public void AnotherAccountCannotShowOne()
    {
        Assert.False(WindowsIdentity.GetCurrent().IsSystem);
        Assert.Null(BlockedServiceSign.Show(out string? failure));
        Assert.StartsWith("Win32 error 1307: ", failure, StringComparison.Ordinal);
        Assert.False(BlockedServiceSign.IsShownBy(Environment.ProcessId));
        Assert.Null(BlockedServiceSign.Show(process, LocalSystem, out _));
    }

    // The traces about one name. Other tests of this process trace as well.
    private sealed class Log : TraceListener
    {
        private readonly string name;
        internal ConcurrentQueue<string> Lines { get; } = [];
        internal Log(string name) { this.name = name; Trace.Listeners.Add(this); }
        public override void TraceEvent(TraceEventCache? eventCache, string source, TraceEventType eventType, int id, string? format, params object?[]? args)
        {
            string line = string.Format(CultureInfo.InvariantCulture, format ?? string.Empty, args ?? []);
            if (line.Contains(name + " ", StringComparison.Ordinal)) { Lines.Enqueue(line); }
        }
        public override void Write(string? message) { }
        public override void WriteLine(string? message) { }
        protected override void Dispose(bool disposing) { Trace.Listeners.Remove(this); base.Dispose(disposing); }
    }

    private sealed class Squatter : IDisposable
    {
        private readonly SafeWaitHandle handle;
        internal Squatter(string name, string access)
        {
            handle = BlockedServiceSign.Create(name, new RawSecurityDescriptor(access), out int error);
            Assert.Equal(0, error);
        }
        public void Dispose() => handle.Dispose();
    }
}
