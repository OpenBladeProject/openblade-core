using System.Globalization;
using System.Management;

namespace OpenBlade.Platform;

// Which start of Windows this is, as the time Windows gives for it. Windows
// moves that time when its clock is set, and "Shut down" with Fast Startup
// keeps it. So the same value means the same start, and another value alone is
// no proof of a restart. Journals of earlier builds hold this exact text.
public static class WindowsBootIdentity
{
    public static string Read()
    {
        using var query = new ManagementObjectSearcher("SELECT LastBootUpTime FROM Win32_OperatingSystem");
        query.Options.Timeout = TimeSpan.FromSeconds(2);
        using ManagementObjectCollection results = query.Get();
        foreach (ManagementBaseObject result in results)
        {
            using (result)
            {
                if (result["LastBootUpTime"] is string value && !string.IsNullOrWhiteSpace(value))
                {
                    return ManagementDateTimeConverter.ToDateTime(value).ToUniversalTime().ToString("O", CultureInfo.InvariantCulture);
                }
            }
        }
        throw new InvalidOperationException("Windows boot identity is unavailable.");
    }
}
