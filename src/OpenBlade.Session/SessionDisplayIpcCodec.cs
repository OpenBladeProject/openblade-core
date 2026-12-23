using OpenBlade.Contracts;
using OpenBlade.Display;

namespace OpenBlade.Session;

public static class SessionDisplayIpcCodec
{
    private const int MaximumKeyLength = 1024;
    private const int MaximumTextLength = 4096;

    private static readonly SessionIpcFraming Framing = new(
        "display",
        SessionDisplayIpc.MaximumMessageBytes);

    public static Task WriteRequestAsync(
        Stream stream,
        SessionDisplayRequest request,
        CancellationToken cancellationToken = default)
    {
        ValidateRequest(request);
        return Framing.WriteAsync(stream, request, cancellationToken);
    }

    public static async Task<SessionDisplayRequest> ReadRequestAsync(
        Stream stream,
        CancellationToken cancellationToken = default)
    {
        SessionDisplayRequest request = await Framing.ReadAsync<SessionDisplayRequest>(
            stream,
            cancellationToken).ConfigureAwait(false);
        ValidateRequest(request);
        return request;
    }

    public static Task WriteResponseAsync(
        Stream stream,
        SessionDisplayResponse response,
        CancellationToken cancellationToken = default)
    {
        ValidateResponse(response);
        return Framing.WriteAsync(stream, response, cancellationToken);
    }

    public static async Task<SessionDisplayResponse> ReadResponseAsync(
        Stream stream,
        CancellationToken cancellationToken = default)
    {
        SessionDisplayResponse response = await Framing.ReadAsync<SessionDisplayResponse>(
            stream,
            cancellationToken).ConfigureAwait(false);
        ValidateResponse(response);
        return response;
    }

    private static void ValidateRequest(SessionDisplayRequest? request)
    {
        if (request is null)
        {
            throw new InvalidDataException("Session display IPC request is missing.");
        }

        ValidateEnvelope(request.Version, request.RequestId);
        bool valid = request switch
        {
            QueryDisplayRequest => true,
            SetRefreshRateRequest value =>
                IsManualSource(value.ExpectedPowerSource) && ValidKey(value.RefreshRateKey),
            SetHdrRequest value => IsManualSource(value.ExpectedPowerSource),
            SetColorProfileRequest value =>
                IsManualSource(value.ExpectedPowerSource) && ValidKey(value.ColorProfileKey),
            SetBrightnessRequest value =>
                IsManualSource(value.ExpectedPowerSource) && value.Percent <= 100,
            ApplyDisplayProfileRequest value =>
                IsConfirmed(value.ExpectedPowerSource) && ValidSettings(value.Settings),
            _ => false,
        };
        if (!valid)
        {
            throw new InvalidDataException("Session display IPC request body is invalid.");
        }
    }

    private static void ValidateResponse(SessionDisplayResponse? response)
    {
        if (response is null)
        {
            throw new InvalidDataException("Session display IPC response is missing.");
        }

        ValidateEnvelope(response.Version, response.RequestId);
        bool validError = response.Status == SessionDisplayOperationStatus.Succeeded
            ? response.Error is null
            : !string.IsNullOrWhiteSpace(response.Error)
                && response.Error.Length <= MaximumTextLength
                && string.Equals(response.Error, response.Error.Trim(), StringComparison.Ordinal);
        bool valid = Enum.IsDefined(response.Status)
            && validError
            && ValidSnapshot(response.State);
        if (!valid)
        {
            throw new InvalidDataException("Session display IPC response body is invalid.");
        }
    }

    private static void ValidateEnvelope(int version, Guid requestId)
    {
        if (version != SessionDisplayIpc.ProtocolVersion)
        {
            throw new InvalidDataException("Session display IPC protocol version is unsupported.");
        }
        if (requestId == Guid.Empty)
        {
            throw new InvalidDataException("Session display IPC request ID is missing.");
        }
    }

    private static bool ValidSettings(DisplayProfileSettings? settings) =>
        settings is not null
        && (settings.RefreshRateKey is null || ValidKey(settings.RefreshRateKey))
        && (settings.ColorProfileKey is null || ValidKey(settings.ColorProfileKey))
        && settings.BrightnessPercent is not > 100;

    private static bool ValidSnapshot(DisplaySettingsSnapshot? state) =>
        state is not null
        && state.Width >= 0
        && state.Height >= 0
        && state.RefreshOptions is not null
        && state.ColorProfiles is not null
        && state.SupportedBrightnessLevels is not null
        && state.RefreshOptions.Count <= 64
        && state.ColorProfiles.Count <= 64
        && state.SupportedBrightnessLevels.Count <= 101
        && state.SupportedBrightnessLevels.All(level => level <= 100)
        && state.BrightnessPercent is not > 100
        && (state.CurrentRefreshKey is null || ValidKey(state.CurrentRefreshKey))
        && (state.ActiveColorProfileId is null || ValidKey(state.ActiveColorProfileId))
        && (state.Message is null || state.Message.Length <= MaximumTextLength)
        && state.RefreshOptions.All(option =>
            option is not null
            && ValidKey(option.Key)
            && !string.IsNullOrWhiteSpace(option.Name)
            && option.Name.Length <= MaximumTextLength)
        && state.ColorProfiles.All(profile =>
            profile is not null
            && ValidKey(profile.Id)
            && !string.IsNullOrWhiteSpace(profile.Name)
            && profile.Name.Length <= MaximumTextLength);

    private static bool ValidKey(string value) =>
        !string.IsNullOrWhiteSpace(value)
        && value.Length <= MaximumKeyLength
        && string.Equals(value, value.Trim(), StringComparison.Ordinal)
        && !value.Any(char.IsControl);

    private static bool IsManualSource(PowerSource source) =>
        IsConfirmed(source) || source == PowerSource.ExternalUnknown;

    private static bool IsConfirmed(PowerSource source) => source is
        PowerSource.PluggedIn or PowerSource.Battery or PowerSource.UsbC;
}
