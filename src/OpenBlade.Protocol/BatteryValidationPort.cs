namespace OpenBlade.Protocol;

public interface IBatteryValidationRunFactory
{
    Task<HidSessionResult<IBatteryValidationPort>> OpenAsync(
        CancellationToken cancellationToken);
}

public interface IBatteryValidationPort : IAsyncDisposable
{
    Task<HidSessionResult<BatteryValidationSetting>> QueryAsync(
        CancellationToken cancellationToken);

    Task<HidSessionResult<HidUnit>> ApplyAsync(
        BatteryValidationSetting setting,
        CancellationToken cancellationToken);
}
