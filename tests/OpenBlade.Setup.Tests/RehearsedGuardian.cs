#if OPENBLADE_NATIVE_PACKAGE_TESTS
namespace OpenBlade.Setup.Tests;

// A Fan Stop guardian process on a RehearsedComputer. Nothing in a rehearsal
// ends one from outside: it stays until the test removes it, or it returns the
// fans to Automatic and ends when its Service stops.
internal sealed class RehearsedGuardian(Func<string?> image)
{
    // The guardian of a running Service: what it does when that Service stops.
    internal Action? ServiceStopped { get; init; }

    // It ended after Windows listed it.
    internal bool HasEnded { get; set; }

    internal string? ReadImage() => image();
    internal void ServiceEnded() => ServiceStopped?.Invoke();
}
#endif
