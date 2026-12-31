using OpenBlade.Contracts;

namespace OpenBlade.Service;

internal readonly record struct ServiceTransitionWriteProgress(
    bool Attempted, bool ConfirmationUnavailable, bool Confirmed);

// Persistence belongs to the caller. These facts describe only hardware application,
// including partial completion before a later refusal or unconfirmed submission.
internal sealed record ServiceTransitionApplicationOutcome(
    bool FullyApplied,
    bool StopFurtherWrites,
    bool SubmissionPossible,
    bool AnyConfirmedWrites,
    string Message,
    FullTransitionApplyOutcome? Subsystems = null,
    bool AnyWritesAttempted = false)
{
    private LaptopControlBatchOutcome? LaptopControls { get; init; }

    internal static ServiceTransitionApplicationOutcome Interrupted(
        string message, bool submissionPossible = false) =>
        new(false, true, submissionPossible, false, message);

    internal static ServiceTransitionApplicationOutcome Interrupted(
        string message, ServiceTransitionWriteProgress progress) =>
        new(false, true, progress.ConfirmationUnavailable, progress.Confirmed, message,
            AnyWritesAttempted: progress.Attempted);

    internal static ServiceTransitionApplicationOutcome From(
        FullTransitionApplyOutcome outcome, LaptopControlBatchOutcome laptopControls,
        bool laptopSubmissionPossible, ServiceTransitionWriteProgress boundary, string message)
    {
        bool uncertain = outcome.ConfirmationUnavailable?.Count > 0
            || laptopSubmissionPossible || boundary.ConfirmationUnavailable;
        return new(IsComplete(outcome, laptopControls, uncertain, static _ => true),
            uncertain || outcome.DeviceAccessFailed || laptopControls.StopFurtherWrites,
            uncertain, outcome.ReadbackMatched.Any(outcome.WriteAttempted.Contains)
                || laptopControls.AnyConfirmedWrites || boundary.Confirmed,
            message, outcome, outcome.WriteAttempted.Count > 0
                || laptopControls.AnyWritesAttempted || boundary.Attempted)
        { LaptopControls = laptopControls };
    }

    // The same facts without the settings that this laptop does not owe: they count
    // neither as a failure nor in the message.
    internal ServiceTransitionApplicationOutcome OwedOnly(Func<DeviceSubsystem, bool> owes)
    {
        if (Subsystems is not { } outcome || LaptopControls is not { } laptopControls) { return this; }
        string message = Message;
        foreach (DeviceSubsystem subsystem in DeviceSubsystemOrder.Default.Where(subsystem => !owes(subsystem)))
        {
            message = Replaced(message, ResultFor(outcome.Results, subsystem).Message, null);
        }
        if (laptopControls.OfferedOnly.Message != laptopControls.Message)
        {
            message = Replaced(message, laptopControls.Message!, laptopControls.OfferedOnly.Message);
        }
        return this with
        {
            FullyApplied = IsComplete(outcome, laptopControls.OfferedOnly, SubmissionPossible, owes),
            Message = message,
        };
    }

    private static string Replaced(string message, string part, string? with) => part.Length == 0 ? message : string.Join(' ',
        message.Replace(part, with, StringComparison.Ordinal).Split(' ', StringSplitOptions.RemoveEmptyEntries));

    private static bool IsComplete(FullTransitionApplyOutcome outcome, LaptopControlBatchOutcome laptopControls,
        bool uncertain, Func<DeviceSubsystem, bool> owes) =>
        laptopControls.FullyApplied && !outcome.DeviceAccessFailed
        && !uncertain && outcome.DeferredNotSubmitted?.Count is not > 0
        && DeviceSubsystemOrder.Default.All(subsystem => !owes(subsystem)
            || ResultFor(outcome.Results, subsystem).Status is ControlResultStatus.Applied or ControlResultStatus.Unchanged);

    private static ControlResult ResultFor(SubsystemApplyResults results, DeviceSubsystem subsystem) => subsystem switch
    {
        DeviceSubsystem.Performance => results.Performance,
        DeviceSubsystem.Fans => results.Fans,
        DeviceSubsystem.Battery => results.Battery,
        _ => results.Lighting,
    };

    internal ControlOperationResult ToOperationResult(bool intentStored = false) => new(
        FullyApplied ? ControlOperationStatus.Applied
            : intentStored ? ControlOperationStatus.Stored
            : SubmissionPossible || AnyConfirmedWrites || AnyWritesAttempted ? ControlOperationStatus.Failed
            : ControlOperationStatus.Blocked,
        Message);
}
