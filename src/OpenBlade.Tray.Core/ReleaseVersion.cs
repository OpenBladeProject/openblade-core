namespace OpenBlade.Tray;

// Setup compiles this file as well.
public static class ReleaseVersion
{
    public static bool TryParse(string? value, out Version version)
    {
        version = new Version(0, 0, 0, 0);
        if (string.IsNullOrWhiteSpace(value))
        {
            return false;
        }

        ReadOnlySpan<char> candidate = value.Trim();
        if (candidate.Length > 0 && (candidate[0] is 'v' or 'V'))
        {
            candidate = candidate[1..];
        }

        if (TryParseNightly(candidate.ToString(), out version))
        {
            return true;
        }

        int suffix = candidate.IndexOfAny('-', '+');
        if (suffix >= 0)
        {
            candidate = candidate[..suffix];
        }

        if (!Version.TryParse(candidate, out Version? parsed) || parsed is null)
        {
            return false;
        }

        version = new Version(
            parsed.Major,
            parsed.Minor,
            Math.Max(parsed.Build, 0),
            Math.Max(parsed.Revision, 0));
        return true;
    }

    public static bool TryParseNightly(string? value, out Version version)
    {
        version = new Version(0, 0, 0, 0);
        if (string.IsNullOrWhiteSpace(value))
        {
            return false;
        }

        ReadOnlySpan<char> candidate = value.Trim();
        if (candidate.Length > 0 && (candidate[0] is 'v' or 'V'))
        {
            candidate = candidate[1..];
        }

        int metadata = candidate.IndexOf('+');
        if (metadata >= 0)
        {
            candidate = candidate[..metadata];
        }

        const string nightlyMarker = "-nightly.";
        int nightly = candidate.IndexOf(
            nightlyMarker,
            StringComparison.OrdinalIgnoreCase);
        if (nightly <= 0)
        {
            return false;
        }

        ReadOnlySpan<char> revision = candidate[(nightly + nightlyMarker.Length)..];
        const string attemptMarker = "-attempt.";
        int attempt = revision.IndexOf(
            attemptMarker,
            StringComparison.OrdinalIgnoreCase);
        if (attempt >= 0)
        {
            ReadOnlySpan<char> attemptNumber = revision[(attempt + attemptMarker.Length)..];
            if (!int.TryParse(attemptNumber, out int parsedAttempt) || parsedAttempt <= 0)
            {
                return false;
            }

            revision = revision[..attempt];
        }

        if (!int.TryParse(revision, out int parsedRevision)
            || parsedRevision <= 0
            || parsedRevision > ushort.MaxValue
            || !Version.TryParse(candidate[..nightly], out Version? parsed)
            || parsed is null
            || parsed.Revision > 0)
        {
            return false;
        }

        version = new Version(
            parsed.Major,
            parsed.Minor,
            Math.Max(parsed.Build, 0),
            parsedRevision);
        return true;
    }
}
