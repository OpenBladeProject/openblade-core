using System.ComponentModel;
using System.Globalization;
using System.Text;
using OpenBlade.NativeCustody;
using OpenBlade.Setup;

namespace OpenBlade.Setup.Tests;

public sealed class SetupFailureDetailsTests
{
    [Fact]
    public void RecoverySteps_PreserveOriginalCopyFileAndItsArgument()
    {
        var inner = new RecordingSetupProgressReporter();
        using var reporter = new LoggingSetupProgressReporter(inner, new SetupLog(null));
        reporter.Report(SetupProgressCode.CopyFile, "OpenBlade.Tray.dll");
        reporter.Report(SetupProgressCode.RestoreFiles);
        reporter.Report(SetupProgressCode.RestorePreviousState);
        reporter.Report(SetupProgressCode.InstallService);

        reporter.ReportFailure(new IOException("File locked"));

        SetupProgressEvent failure = inner.Events.Last();
        Assert.Equal(SetupProgressCode.Failure, failure.Code);
        Assert.Equal(["CopyFile", "OpenBlade.Tray.dll", "File locked", ""], failure.Arguments);
    }

    [Fact]
    public void BeforeFirstStep_DefaultsToNeutralSetupPreparation()
    {
        var inner = new RecordingSetupProgressReporter();
        using var reporter = new LoggingSetupProgressReporter(inner, new SetupLog(null));

        reporter.ReportFailure(new InvalidOperationException("Cannot start"));

        Assert.Equal(["PrepareSetup", "", "Cannot start", ""], Assert.Single(inner.Events).Arguments);
    }

    [Fact]
    public void NestedTransactionAggregates_SeparateOriginalCauseAndEveryRecoveryFailure()
    {
        Exception error = new AggregateException("outer transaction",
            new AggregateException("inner transaction",
                new InvalidOperationException("Cannot copy", new IOException("File locked")),
                new IOException("Staging cleanup failed")),
            new UnauthorizedAccessException("Service rollback denied"));

        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.CopyFile, "payload.dll"), error);

        Assert.Equal("Cannot copy; File locked", failure.Arguments[2]);
        Assert.Equal("inner transaction; Staging cleanup failed; outer transaction; Service rollback denied", failure.Arguments[3]);
        Assert.DoesNotContain("rollback", failure.Arguments[2], StringComparison.Ordinal);
    }

    // The sentence that says what to do comes last, so it must not be cut.
    [Theory]
    [InlineData("en-US", true)]
    [InlineData("ru-RU", true)]
    [InlineData("zh-CN", true)]
    [InlineData("qps-ploc", true)]
    [InlineData("en-US", false)]
    [InlineData("ru-RU", false)]
    [InlineData("zh-CN", false)]
    [InlineData("qps-ploc", false)]
    public void ABlockedServiceIsReportedWithTheNextStep(string culture, bool recordsUnconfirmed)
    {
        CultureInfo before = CultureInfo.CurrentUICulture;
        try
        {
            CultureInfo.CurrentUICulture = CultureInfo.GetCultureInfo(culture);
            var blocked = new SetupServiceBlockedException(recordsUnconfirmed);

            SetupProgressEvent failure = SetupFailureDetails.Create(SetupProgressEvent.Create(SetupProgressCode.InstallService), blocked);

            Assert.Equal(blocked.Message, failure.Arguments[2]);
            Assert.Equal(culture == "en-US", blocked.Message.EndsWith("report a problem on GitHub and attach the setup log.", StringComparison.Ordinal));
            Assert.Equal(culture == "en-US" && recordsUnconfirmed, blocked.Message.Contains("another version", StringComparison.Ordinal));
            Assert.Equal(culture == "en-US" && !recordsUnconfirmed, blocked.Message.Contains("Restart the computer", StringComparison.Ordinal));
        }
        finally { CultureInfo.CurrentUICulture = before; }
    }

    [Theory]
    [InlineData(true, "")]
    [InlineData(false, " and left stopped, as it was before")]
    public void RestoredPreviousVersion_SaysSoOnceWithItsReason(bool running, string state)
    {
        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.CopyFile, "payload.dll"),
            new SetupPreviousVersionRestoredException(new IOException("File locked"), running));

        Assert.Equal($"Setup did not finish. The previous version of OpenBlade was restored{state}. Reason: File locked", failure.Arguments[2]);
        Assert.Equal("", failure.Arguments[3]);
    }

    [Fact]
    public void IncompleteRestoration_ShowsTheNextStepFirst()
    {
        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.CopyFile, "payload.dll"),
            new SetupRestoreIncompleteException(new IOException("File locked"),
                [new TimeoutException("Out of time"), new TimeoutException("Out of time"), new IOException("Service failed")]));

        Assert.Equal("Setup did not finish and could not put everything back. Restart the computer, then run Setup again. Reason: File locked", failure.Arguments[2]);
        Assert.Equal("Out of time; Service failed", failure.Arguments[3]);
    }

    // The next step or the reason would otherwise break off in the middle.
    [Fact]
    public void WrapperThatQuotesItsCause_IsShownWholeAndOnce()
    {
        var cause = new IOException("Fan Stop has not finished. " + new string('x', 180));
        string text = new string('a', 230) + " Reason: " + cause.Message;
        foreach (Exception inner in (Exception[])[cause, new AggregateException(cause, new IOException("The marker is locked"))])
        {
            SetupProgressEvent failure = SetupFailureDetails.Create(
                SetupProgressEvent.Create(SetupProgressCode.RemoveService), new InvalidOperationException(text, inner));

            Assert.StartsWith(text, failure.Arguments[2], StringComparison.Ordinal);
            Assert.Equal(inner == cause, failure.Arguments[2] == text);
        }
    }

    // The graphical installer shows this argument. Another message is cut after
    // 240 characters, which is in the middle of the next step in Russian.
    [Theory]
    [InlineData("en-US")]
    [InlineData("ru-RU")]
    [InlineData("zh-CN")]
    [InlineData("qps-ploc")]
    public void NativeRecordRefusals_ReachTheInstallerWhole(string cultureName)
    {
        using CultureScope culture = new(cultureName);
        foreach (string english in (string[])[
            "Setup could not check the records of another OpenBlade version, because a program is using them. Nothing was changed. Run this installer again. If this happens again, restart the computer and try again.",
            "Setup has not finished setting aside the damaged records of another OpenBlade version. Nothing was changed. Run this installer again.",
            "Setup could not move the records now, because a program is using them. Restart Windows and try again.",
            "OpenBlade is still running, so Setup did not move the records. Restart Windows and try again.",
            "The records were moved, but Setup could not finish. Restart Windows and try again.",
            "This installer's version of OpenBlade cannot start on this computer, because a later version was not removed completely. Nothing was changed. Run the installer of the later version again.",
            "This version of OpenBlade cannot start on this computer, because it cannot read the records that another version left here. Nothing was changed. Install the newest OpenBlade version. If this is already the newest version, report a problem on GitHub and attach the setup log.",
            "This version of OpenBlade cannot start on this computer, because it cannot read the records that another version left here. Nothing was changed. Install the newest OpenBlade version. If this is already the newest version, report a problem on GitHub.",
            "This version of OpenBlade cannot start on this computer, because the records that another version left here are damaged. Nothing was changed. If a newer OpenBlade version exists, install that. Otherwise choose \"Move damaged records\" in the window of the OpenBlade installer.",
            "OpenBlade is off, because its damaged records are waiting to be moved. To continue, restart Windows. Use Restart, not Shut down. Then choose \"Move damaged records\" in the newest OpenBlade installer. To leave the records where they are and turn OpenBlade on again, choose \"Move damaged records\" now, then Cancel.",
            "OpenBlade is off, because its damaged records are waiting to be moved. To continue, choose \"Move damaged records\" in the newest OpenBlade installer. To leave the records where they are and turn OpenBlade on again, choose \"Move damaged records\", then No."])
        {
            string text = SetupStrings.Get(english);
            Assert.Equal(cultureName == "en-US", text == english);
            Assert.Equal(text, SetupFailureDetails.Create(SetupProgressEvent.Create(SetupProgressCode.PrepareSetup), new SetupNativeRecordsRefusedException(text)).Arguments[2]);
        }
        string moved = SetupStrings.Format("Setup could not move this record: {0}. The records that were moved already are safe. Restart Windows and try again.", @"C:\ProgramData\OpenBlade.NativeEpochs\managed-handoff-bootstrap-v2.bin");
        Assert.Equal(moved, SetupFailureDetails.Create(SetupProgressEvent.Create(SetupProgressCode.PrepareSetup), new SetupNativeRecordsRefusedException(moved)).Arguments[2]);
        string deleted = SetupStrings.Format(WindowsNativeEpochFiles.StoreIsBeingDeletedText, @"C:\ProgramData\OpenBlade.NativeEpochs");
        Assert.Equal(cultureName == "en-US", deleted == WindowsNativeEpochFiles.StoreIsBeingDeleted(@"C:\ProgramData\OpenBlade.NativeEpochs").Message);
        Assert.Equal(deleted, SetupFailureDetails.Create(SetupProgressEvent.Create(SetupProgressCode.PrepareSetup), new InvalidOperationException(deleted)).Arguments[2]);
    }

    // The graphical installer needs the state before it shows the failure.
    [Fact]
    public void TheStateOfDamagedRecordsComesBeforeTheFailure()
    {
        var inner = new RecordingSetupProgressReporter();
        using var reporter = new LoggingSetupProgressReporter(inner, new SetupLog(null));
        reporter.Report(SetupProgressCode.ReadInstallState);
        reporter.ReportFailure(new SetupNativeRecordsRefusedException("Off") { Records = SetupRecordsState.WaitsForRestart });
        Assert.Equal(["ReadInstallState", "RecordsDamaged WaitsForRestart", "Failure ReadInstallState"],
            inner.Events.Select(entry => (entry.Code + " " + entry.Arguments.FirstOrDefault()).TrimEnd()));
        inner.Events.Clear();
        reporter.ReportFailure(new SetupNativeRecordsRefusedException("Another reason"));
        Assert.Equal([SetupProgressCode.Failure], inner.Events.Select(entry => entry.Code));
    }

    [Fact]
    public void ClosedNativeRecords_KeepTheWholeNextStep()
    {
        var closed = new SetupNativeRecordsClosedException();
        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.StopServiceForReplacement), closed);

        Assert.Equal(closed.Message, failure.Arguments[2]);
        Assert.EndsWith("Run the previous version's installer, then run this installer again.", failure.Arguments[2], StringComparison.Ordinal);
        Assert.Equal("", failure.Arguments[3]);
    }

    [Fact]
    public void RecoverySummary_RetainsBackupGuidanceWithoutConflatingPrimaryAndSecondaryFailures()
    {
        const string backup = @"C:\Program Files\OpenBlade.rollback.0123456789abcdef0123456789abcdef";
        string context = $"Payload activation and restoration failed. The prior installation is retained at '{backup}'.";
        var error = new AggregateException(context,
            new IOException("Activation failed"), new UnauthorizedAccessException("Restore denied"));

        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.ActivateFiles), error);

        Assert.Equal("Activation failed", failure.Arguments[2]);
        Assert.Equal($"{context}; Restore denied", failure.Arguments[3]);
        Assert.DoesNotContain("Activation failed", failure.Arguments[3], StringComparison.Ordinal);
        Assert.InRange(failure.Arguments[3].Length, 1, 512);
    }

    [Fact]
    public void DefaultAggregateText_DoesNotHideActualAdditionalFailure()
    {
        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.VerifyPayload),
            new AggregateException(new IOException("Manifest mismatch"), new IOException("Staging cleanup failed")));

        Assert.Equal("Manifest mismatch", failure.Arguments[2]);
        Assert.Equal("Staging cleanup failed", failure.Arguments[3]);
    }

    [Fact]
    public void CauseMessages_AreDistinctAndRetainNativeErrorCode()
    {
        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.InstallService),
            new InvalidOperationException("Service failed",
                new InvalidOperationException("Service failed", new Win32Exception(5, "Access denied"))));

        Assert.Equal("Service failed; Access denied (Win32 5, HRESULT 0x80004005)", failure.Arguments[2]);
        Assert.Empty(failure.Arguments[3]);
    }

    [Theory]
    [InlineData("\r\n\t\0message\u2028", "    message ")]
    public void Arguments_AreSingleLineValidUnicode(string message, string expected)
    {
        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.InstallService), new Exception(message));

        Assert.Equal(expected, failure.Arguments[2]);
        Assert.Equal(failure.Arguments[2], new UTF8Encoding(false, true).GetString(
            new UTF8Encoding(false, true).GetBytes(failure.Arguments[2])));
    }

    [Fact]
    public void InvalidUnicode_IsReplacedBeforeEncoding()
    {
        // Build at runtime; custom-attribute metadata cannot preserve an unpaired surrogate.
        string message = "broken" + (char)0xd800 + "text";
        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.InstallService), new Exception(message));

        Assert.Equal("broken\ufffdtext", failure.Arguments[2]);
    }

    [Fact]
    public void ArgumentLimit_DoesNotSplitASurrogatePair()
    {
        string message = new string('a', 511) + "\U0001f600";
        SetupProgressEvent failure = SetupProgressEvent.Create(
            SetupProgressCode.Failure, "InstallService", "", message, "");

        Assert.Equal(new string('a', 511), failure.Arguments[2]);
    }

    [Fact]
    public void LongWrapperMessage_RetainsUsefulInnerCause()
    {
        SetupProgressEvent failure = SetupFailureDetails.Create(
            SetupProgressEvent.Create(SetupProgressCode.InstallService),
            new InvalidOperationException(new string('a', 600), new IOException("File locked")));

        Assert.EndsWith("; File locked", failure.Arguments[2], StringComparison.Ordinal);
        Assert.InRange(failure.Arguments[2].Length, 1, 512);
    }

    [Fact]
    public void Cancellation_IsReportedWithoutChangingTheExceptionOrToken()
    {
        using var source = new CancellationTokenSource();
        source.Cancel();
        var error = new OperationCanceledException("User canceled", source.Token);
        var inner = new RecordingSetupProgressReporter();
        using var reporter = new LoggingSetupProgressReporter(inner, new SetupLog(null));

        reporter.ReportFailure(error);

        Assert.Equal(source.Token, error.CancellationToken);
        Assert.True(error.CancellationToken.IsCancellationRequested);
        Assert.Equal("User canceled", Assert.Single(inner.Events).Arguments[2]);
    }

    [Fact]
    public void BrokenPipe_DisablesProgressWithoutChangingFailureHandling()
    {
        var writer = new BrokenPipeWriter();
        using var reporter = new LoggingSetupProgressReporter(
            new TextWriterSetupProgressReporter(writer), new SetupLog(null));

        reporter.ReportFailure(new IOException("Original error"));
        reporter.ReportFailure(new IOException("Original error"));

        Assert.Equal(1, writer.WriteAttempts);
    }

    [Fact]
    public void UnexpectedProgressSinkFailure_IsBestEffort()
    {
        using var reporter = new LoggingSetupProgressReporter(new ThrowingReporter(), new SetupLog(null));

        reporter.ReportFailure(new IOException("Original error"));
    }

    private sealed class BrokenPipeWriter : StringWriter
    {
        public int WriteAttempts { get; private set; }
        public override void WriteLine(string? value)
        {
            WriteAttempts++;
            throw new IOException("UI disconnected");
        }
    }

    private sealed class ThrowingReporter : ISetupProgressReporter
    {
        public void Report(SetupProgressEvent progress) => throw new InvalidOperationException("Sink unavailable");
        public void Dispose() { }
    }
}
