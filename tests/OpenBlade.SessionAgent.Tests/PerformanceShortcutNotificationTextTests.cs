using OpenBlade.Contracts;
using OpenBlade.SessionAgent;

namespace OpenBlade.SessionAgent.Tests;

public sealed class PerformanceShortcutNotificationTextTests
{
    [Theory]
    [InlineData("The performance button selected Silent.", PerformancePreset.Silent)]
    [InlineData("Fn+P selected Performance.", PerformancePreset.Performance)]
    [InlineData("The performance button selected BatteryBalanced.", PerformancePreset.BatteryBalanced)]
    [InlineData("Fn+P selected BatterySaver.", PerformancePreset.BatterySaver)]
    [InlineData("The performance button selected Custom.", PerformancePreset.Custom)]
    [InlineData("Fn+P selected Turbo.", PerformancePreset.Turbo)]
    [InlineData("Fn+P selected Gaming.", PerformancePreset.Gaming)]
    [InlineData("Fn+P selected Creator.", PerformancePreset.Creator)]
    [InlineData("Fn+P selected Maximum Power.", PerformancePreset.MaximumPower)]
    [InlineData("Fn+P selected MaximumPower.", PerformancePreset.MaximumPower)]
    public void SelectedPresetCanBeComparedWithOptimisticFeedback(
        string serviceMessage,
        PerformancePreset expected)
    {
        Assert.True(PerformanceShortcutNotificationText.TryGetSelectedPreset(
            serviceMessage,
            out PerformancePreset actual));
        Assert.Equal(expected, actual);
    }

    [Theory]
    [InlineData("Fn+P selected Maximum  Power.")]
    [InlineData("Fn+P selected maximum power.")]
    [InlineData("Fn+P selected Max imumPower.")]
    [InlineData("Performance changed to Silent.")]
    public void UnrecognizedPresetSpellingIsNotNormalized(string message)
    {
        Assert.False(PerformanceShortcutNotificationText.TryGetSelectedPreset(message, out _));
    }
}
