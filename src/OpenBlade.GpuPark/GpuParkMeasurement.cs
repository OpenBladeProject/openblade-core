namespace OpenBlade.GpuPark;

internal readonly record struct GpuParkSample(TimeSpan Time, double MilliwattHours, bool OnBattery, bool? GpuAsleep, bool? SlotAsleep);

/// <summary>
/// The average power over a minute on battery, from the energy that the battery reports. Its watts are of one
/// moment, but its remaining energy is exact, so the average runs between two reports.
/// </summary>
/// <param name="Noise">How much the two halves differ. The verdict asks for more than this.</param>
/// <param name="SlotShare">How much of the time Windows had the GPU's slot asleep, from 0 to 1.</param>
internal sealed record GpuParkReading(double Watts, double Noise, bool GpuAsleep, bool? SlotSlept, double SlotShare);

internal enum GpuParkVerdict { Works, NoSaving, Unclear }

internal sealed class GpuParkMeasurement(bool requireGpuAsleep)
{
    internal static readonly TimeSpan Settle = TimeSpan.FromSeconds(10);
    internal static readonly TimeSpan Window = TimeSpan.FromSeconds(60);
    internal static readonly TimeSpan Limit = TimeSpan.FromSeconds(240);
    private static readonly TimeSpan LongestGap = TimeSpan.FromSeconds(10);

    private readonly List<(TimeSpan Time, double Energy)> reports = [];
    private TimeSpan? begin;
    private TimeSpan since;
    private TimeSpan? previous;
    private double? lastEnergy;
    private bool? slotSlept;
    private int slotAsleep;
    private int slotAwake;

    /// <summary>The reading once there is enough to go on, or null to keep sampling.</summary>
    internal GpuParkReading? Add(GpuParkSample sample)
    {
        begin ??= since = sample.Time;
        if (previous is { } earlier && (sample.Time < earlier || sample.Time - earlier > LongestGap))
        {
            throw new GpuParkMeasurementException("The laptop slept or its clock changed.");
        }
        previous = sample.Time;
        if (!sample.OnBattery) { throw new GpuParkMeasurementException("The charger was plugged in."); }
        if (requireGpuAsleep && sample.GpuAsleep is not true)
        {
            // Start over: this measures a sleeping GPU.
            since = sample.Time;
            reports.Clear();
            slotAsleep = slotAwake = 0;
        }
        if (sample.Time - since >= Settle)
        {
            if (sample.SlotAsleep is true) { slotAsleep++; slotSlept = true; }
            else
            {
                slotAwake++;
                if (sample.SlotAsleep is false) { slotSlept ??= false; }
            }
            if (lastEnergy is { } last && last != sample.MilliwattHours)
            {
                reports.Add((sample.Time, sample.MilliwattHours));
            }
        }
        lastEnergy = sample.MilliwattHours;
        if (reports.Count >= 4 && sample.Time - reports[0].Time >= Window)
        {
            (TimeSpan, double) middle = reports[reports.Count / 2];
            return new GpuParkReading(
                AverageWatts(reports[0], reports[^1]),
                Math.Abs(AverageWatts(reports[0], middle) - AverageWatts(middle, reports[^1])),
                requireGpuAsleep, slotSlept, slotAsleep / (double)Math.Max(1, slotAsleep + slotAwake));
        }
        return sample.Time - begin.Value <= Limit ? null
            : throw new GpuParkMeasurementException("The GPU kept waking, or the battery did not report often enough.");
    }

    private static double AverageWatts((TimeSpan Time, double Energy) from, (TimeSpan Time, double Energy) to) =>
        (from.Energy - to.Energy) * 3.6 / (to.Time - from.Time).TotalSeconds;

    /// <summary>
    /// The GPU's own sleep is the best yardstick: with its power cut, parking cannot use more. Where something
    /// keeps the GPU awake, parking has to use clearly less instead.
    /// </summary>
    internal static GpuParkVerdict Judge(GpuParkReading normal, GpuParkReading parked)
    {
        double noise = Math.Max(normal.Noise, parked.Noise);
        if (parked.SlotSlept is false) { return GpuParkVerdict.NoSaving; }
        if (parked.SlotShare < 0.9) { return GpuParkVerdict.Unclear; }
        if (normal.GpuAsleep && normal.SlotShare >= 0.9)
        {
            double extra = parked.Watts - normal.Watts;
            if (extra <= 1.5 && noise <= 3) { return GpuParkVerdict.Works; }
            return extra > 6 && extra > 2 * noise ? GpuParkVerdict.NoSaving : GpuParkVerdict.Unclear;
        }
        double saved = normal.Watts - parked.Watts;
        if (saved >= 5 && saved > 2 * noise) { return GpuParkVerdict.Works; }
        return saved < 2 && noise <= 2 ? GpuParkVerdict.NoSaving : GpuParkVerdict.Unclear;
    }
}

internal sealed class GpuParkMeasurementException(string message) : Exception(message);
