namespace OpenBlade.Contracts.Tests;

public sealed class DiscreteGpuBlockTests
{
    [Theory]
    [InlineData(@"C:\Games\game.exe", true)]
    [InlineData(@"game.exe", false)]
    [InlineData(@"C:\Games\..\game.exe", false)]
    [InlineData(@"C:\Games\readme.txt", false)]
    [InlineData("", false)]
    public void Settings_AcceptOnlyNormalizedExecutablePaths(string path, bool expected) =>
        Assert.Equal(expected, DiscreteGpuBlockSettings.IsWellFormed(new() { AllowedApps = [path] }));

    [Fact]
    public void Settings_RejectMissingDuplicateAndTooManyApps()
    {
        Assert.False(DiscreteGpuBlockSettings.IsWellFormed(null));
        Assert.False(DiscreteGpuBlockSettings.IsWellFormed(new() { AllowedApps = null! }));
        Assert.False(DiscreteGpuBlockSettings.IsWellFormed(new() { AllowedApps = [null!] }));
        Assert.False(DiscreteGpuBlockSettings.IsWellFormed(new()
        {
            AllowedApps = [@"C:\Games\game.exe", @"C:\GAMES\Game.exe"],
        }));
        Assert.True(DiscreteGpuBlockSettings.IsWellFormed(new() { AllowedApps = Apps(32) }));
        Assert.False(DiscreteGpuBlockSettings.IsWellFormed(new() { AllowedApps = Apps(33) }));
    }

    [Fact]
    public void Status_NamesAnAllowedAppOnlyWhileItLiftsTheBlock()
    {
        const string game = @"C:\Games\game.exe";
        var settings = new DiscreteGpuBlockSettings { Enabled = true, AllowedApps = [game] };

        Assert.True(new DiscreteGpuBlockStatus(settings, DiscreteGpuBlockState.Blocking).IsWellFormed);
        Assert.True(new DiscreteGpuBlockStatus(settings, DiscreteGpuBlockState.AllowedAppOpen)
        { OpenAllowedApp = game }.IsWellFormed);
        Assert.False(new DiscreteGpuBlockStatus(settings, DiscreteGpuBlockState.AllowedAppOpen).IsWellFormed);
        Assert.False(new DiscreteGpuBlockStatus(settings, DiscreteGpuBlockState.Blocking)
        { OpenAllowedApp = game }.IsWellFormed);
        Assert.False(new DiscreteGpuBlockStatus(settings, DiscreteGpuBlockState.AllowedAppOpen)
        { OpenAllowedApp = @"C:\Other\app.exe" }.IsWellFormed);
        Assert.False(new DiscreteGpuBlockStatus(settings, (DiscreteGpuBlockState)99).IsWellFormed);
        Assert.False(new DiscreteGpuBlockStatus(settings, DiscreteGpuBlockState.Off)
        { Park = (DiscreteGpuParkState)99 }.IsWellFormed);
        Assert.False(DiscreteGpuBlockSettings.IsWellFormed(new() { Method = (DiscreteGpuMethod)99 }));
    }

    [Fact]
    public async Task Response_WithTheLargestAllowedList_FitsOneMessage()
    {
        // Every character of the free part needs a six-byte JSON escape.
        string[] apps = [.. Enumerable.Range(0, 8).Select(
            index => $@"C:\{new string('é', 1024 - 9)}{index:D2}.exe")];
        var settings = new DiscreteGpuBlockSettings { Enabled = true, AllowedApps = apps };
        Assert.True(DiscreteGpuBlockSettings.IsWellFormed(settings));
        Assert.False(DiscreteGpuBlockSettings.IsWellFormed(new()
        {
            AllowedApps = [$@"C:\{new string('a', 1024 - 6)}.exe"],
        }));
        using var stream = new MemoryStream();

        await IpcMessageCodec.WriteServerFrameAsync(stream,
            new ServiceResponse(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), true, null, null,
                new ControlOperationResult(ControlOperationStatus.Applied, "Read.")
                {
                    DiscreteGpuBlock = new(settings, DiscreteGpuBlockState.AllowedAppOpen) { OpenAllowedApp = apps[0] },
                }),
            CancellationToken.None);

        Assert.InRange(stream.Length, 1, OpenBladeIpc.MaximumMessageBytes);
    }

    private static string[] Apps(int count) =>
        [.. Enumerable.Range(0, count).Select(index => $@"C:\Games\game{index}.exe")];
}
