using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed partial class ExperimentalBladePort
{
    internal const string DisplayModesReview =
        "evidence/source-reviewed-blades/2026-12-22-gpu-and-panel-mode-readouts.json";

    private delegate bool TryDecodeDisplayMode<T>(ReadOnlySpan<byte> payload, out T value);

    // The exact-model table admits every query below, not only their caller.
    private DisplayModeContract? DisplayModes => DisplayModeProtocol.Find(model.ProductId);

    // A mini-LED-only panel mode stays absent until 0D/8F confirms the panel.
    private static bool OffersNativePanelMode(ExperimentalBladeModel model, bool? miniLedPanel) =>
        DisplayModeProtocol.Find(model.ProductId) is { HighResolutionMode: not null } contract
        && (!contract.RequiresMiniLedPanel || miniLedPanel == true);

    internal static DeviceCapabilities WithNativePanelModeAdmission(
        DeviceCapabilities capabilities, ExperimentalBladeModel model, bool? miniLedPanel) =>
        OffersNativePanelMode(model, miniLedPanel)
            ? capabilities with { NativePanelModeAccess = DeviceFeatureAccess.ReadOnly }
            : capabilities;

    internal Task<FirmwareGpuMode?> QueryGpuModeAsync(CancellationToken cancellationToken) =>
        QueryDisplayModeAsync<FirmwareGpuMode>(DisplayModes is not null,
            "GpuMode", DisplayModeProtocol.GpuModeCommandId,
            DisplayModeProtocol.GpuPayloadLength, DisplayModeProtocol.TryDecodeGpuMode, cancellationToken);

    internal Task<bool?> QueryGpuDynamicSwitchAsync(CancellationToken cancellationToken) =>
        QueryDisplayModeAsync<bool>(DisplayModes?.ReadsDynamicSwitch == true,
            "GpuSwitchSupport", DisplayModeProtocol.GpuSwitchSupportCommandId,
            DisplayModeProtocol.GpuPayloadLength, DisplayModeProtocol.TryDecodeDynamicSwitch, cancellationToken);

    internal async Task<NativePanelModeReadout?> QueryNativePanelModeAsync(CancellationToken cancellationToken)
    {
        DisplayModeContract? contract = DisplayModes;
        byte? value = await QueryDisplayModeAsync(OffersNativePanelMode(model, policy.MiniLedPanel),
            "NativePanelMode", DisplayModeProtocol.NativePanelModeCommandId,
            DisplayModeProtocol.NativePanelModePayloadLength,
            (ReadOnlySpan<byte> payload, out byte raw) =>
            {
                raw = payload.Length == DisplayModeProtocol.NativePanelModePayloadLength ? payload[0] : default;
                return DisplayModeProtocol.DecodeNativePanelMode(contract!, payload) is not null;
            },
            cancellationToken).ConfigureAwait(false);
        return value is { } mode ? DisplayModeProtocol.DecodeNativePanelMode(contract!, [mode]) : null;
    }

    // The panel byte is shared with local dimming, so one confirmed read serves both.
    internal async Task<bool?> QueryMiniLedPanelAsync(CancellationToken cancellationToken)
    {
        await operationGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            RequireDisplayModeAdmission(DisplayModes?.RequiresMiniLedPanel == true);
            bool miniLedPanel = await ReadMiniLedPanelAsync(cancellationToken).ConfigureAwait(false);
            policy.ConfirmMiniLedPanel(miniLedPanel);
            return miniLedPanel;
        }
        finally
        {
            operationGate.Release();
        }
    }

    // A reply outside the reviewed contract returns null and keeps the session. A
    // failed exchange throws and ends it. Neither changes write admission.
    private async Task<T?> QueryDisplayModeAsync<T>(bool reviewed, string operation, byte commandId,
        int payloadLength, TryDecodeDisplayMode<T> tryDecode, CancellationToken cancellationToken)
        where T : struct
    {
        await operationGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            RequireDisplayModeAdmission(reviewed);
            ReadOnlyMemory<byte> payload = await ExchangeAsync(operation, DisplayModeProtocol.CommandClass,
                commandId, new byte[payloadLength], false, cancellationToken).ConfigureAwait(false);
            string raw = $"Raw=0x{Convert.ToHexString(payload.Span)}";
            if (!tryDecode(payload.Span, out T value))
            {
                session.RetainQueryFailure(DisplayModeProtocol.CommandClass, commandId,
                    FirmwareQueryOutcome.ContentRejected);
                RecordQuery(operation, "UnsupportedState", raw, "OutsideReviewedContract");
                return null;
            }
            RecordQuery(operation, "Confirmed", $"{raw};Value={value}");
            return value;
        }
        finally
        {
            operationGate.Release();
        }
    }

    private void RequireDisplayModeAdmission(bool reviewed)
    {
        if (!reviewed)
        {
            throw new CapabilityUnavailableException("This display mode query is not reviewed for this exact model.");
        }
        if (!exactHostStillPresent())
        {
            throw new CapabilityUnavailableException("The exact laptop is no longer verified.");
        }
    }

    internal static IEnumerable<ExperimentalFeatureEvidence> DisplayModeFeatureEvidence(ExperimentalBladeModel model)
    {
        if (DisplayModeProtocol.Find(model.ProductId) is not { } contract)
        {
            yield break;
        }

        string[] sources =
        [
            .. DisplayModeSources(model.ProductId).Select(source => $"{SynapseProducts}{model.ProductId}/{source}"),
            DisplayModesReview,
        ];
        yield return new("GpuModeReadout", "SynapseSourceBackedReadOnlyWithoutPhysicalValidation", sources);
        if (contract.HighResolutionMode is not null)
        {
            yield return new(contract.RequiresMiniLedPanel
                    ? "NativePanelModeReadoutOnMiniLedPanels" : "NativePanelModeReadout",
                "SynapseSourceBackedReadOnlyWithoutPhysicalValidation", sources);
        }
    }

    // Main (feature flags, enums), 6737 (0D/8A gate), rzDevice25 (getters)
    // and the UI bundle (guidance, panel labels) of each exact product.
    private static string[] DisplayModeSources(int productId) => productId switch
    {
        0x0253 => [
            "mw/main.11dfb9173b8a1c795ffd.js;SHA256=95A5CB17A346AC87CBF033E734EC18955E8B42BBFD572B666AAED36FBB3342D1",
            "mw/6737.6a4f810f43bf4dd7ea5d.js;SHA256=AC6F2091BC3ABE952B1AA7D8F156F2C6859E3195112A06D15AA03BB41FA81F6A",
            "mw/rzDevice25.1dbf16d259718708f12a.js;SHA256=ED1BEF8C07D7E5BBFEEFE235179B351B85BFAE6F1BCC3A0A131F7A99BB157E1C",
            "ui/static/js/main.cb0bb66b.js;SHA256=F18BBCF3BB5A24FEC8272213DE8AA93E55FFA8E9952F90F5556C3DE62E79EE08"],
        0x028A => [
            "mw/main.3650e97f35689328d442.js;SHA256=270D5D4E4AF9674D2219EFBE609294DC46E1BAF4E08A14AF32306D4495CB5A98",
            "mw/6737.1cc98c1e1650ffce7912.js;SHA256=8B31CFB0033A9C75F5E6E69D914A3A36BAE0A4944886B5CC6D076329434D1DF9",
            "mw/rzDevice25.33bbbe9e1d2d72bdf1a1.js;SHA256=CEF5D482E96F2833C84998E2FE998D0A41AA7CA4483E4E69156424F76475D513",
            "ui/static/js/main.90e358d5.js;SHA256=06C52972C023B65B11DDF1C379671526E96C68B46105FC3EDCC714F0EF4944B0"],
        0x028B => [
            "mw/main.8378c0c79039a3f2ba23.js;SHA256=F227CBA8959DFEE0B898077D4CC77651066B7BFFF8CAA20910E9B3946E026AC4",
            "mw/6737.003892ae34f5de0292c0.js;SHA256=E8A2CFF2F19A59B8F425E7EC70BFF5873551479560005435E1B04B34F9CC7454",
            "mw/rzDevice25.7ffcfe7d1ddb6103ac44.js;SHA256=A9442C86AB7D8F0549E18016324462A52A040E5578410F296BDF72884A383962",
            "ui/static/js/main.8fce5f78.js;SHA256=FF4ACE62F536DAD8E14A674177638FAC74ED462C74FECC7A42D66B2F3616C254"],
        0x028C => [
            "mw/main.825dec01b9aefa0b84ac.js;SHA256=77AD6A8F51278C2950D07AAB3CA4E98EC67001527067F4118F50AF00954EABA1",
            "mw/6737.4b526d5a88f50676de59.js;SHA256=B1A181C2F4A95C1871A5AEEDC5F820DBC991A61A067CB060BAC9ABEBF04EE488",
            "mw/rzDevice25.ceef38d32121535173d9.js;SHA256=D94B40BB4B1AEDD17C0028A625C28D00D8BC14B26361CBF25133A3CE4E5B0C67",
            "ui/static/js/main.ca1e43bb.js;SHA256=9C640FF7F3359DFB8F8D7AA005DB01336F5C05A4EFB25C219550BA6D05A6C407"],
        0x02A0 => [
            "mw/main.57245df0507455a5119e.js;SHA256=D523F5080784B07CB1888C39E636004626E073E2967B85999498030102F85FAE",
            "mw/6737.e50bb836b878190315d7.js;SHA256=651F63DCC0EFC92B0FD7496EE70751707B5F650F20AF5C01C3255B61817C1997",
            "mw/rzDevice25.85ce8530211c29f3c304.js;SHA256=DFB3E3612D36B20910AF02E61A17ED64A1FFD3781E09C63BAAEE7CBEFDEBCA24",
            "ui/static/js/main.0d842862.js;SHA256=B44F2BA2062F49886D4EFD9F68D784E1FB159AD43753EA17BE7B931F58377991"],
        0x02B6 => [
            "mw/main.1b1b68e07824e5af9833.js;SHA256=F1AEEAFF4BBDB631B4E66BF8B2B6415FB0EADDF24343A146787B091F89AA7BDC",
            "mw/6737.63910b6756fd6d249dc6.js;SHA256=488D72368F0EBFB2A4DD80BE68E8C2BAB8020CBBCC65CA786757FEA79507B997",
            "mw/rzDevice25.06135650b7453937e0e8.js;SHA256=0E5BD5C21DD610E5D889F608B2EBB1D80BFC7CA90237FBBC3A292ADBAF06EF90",
            "ui/static/js/main.415cc878.js;SHA256=C22750AAD6E54EE86E04B3D7F7D7DA520636293C209734358FC26A744D84F6B1"],
        0x02B7 => [
            "mw/main.27df2e7ddab0b6bc34cc.js;SHA256=A12CD7047CC1CF093DBB458D703BA4D18CFE77110F47391B180EA5B33BA5E379",
            "mw/6737.7ec91e479ef65c194b6c.js;SHA256=22D359EB7EDA08A9D2F4766EB6898A875A5F009EDB666BA4CD5A0425491AD1DA",
            "mw/rzDevice25.60bfcef58690c8bb715d.js;SHA256=2D69449422DAC50C23A0EC81A5421CAB178BD04610725273FA67497574195491",
            "ui/static/js/main.65ed4ee5.js;SHA256=74ECA71816B57B4C9BE3F83D3E5D894F95A2050D88FB2DF4B63A5AFFF5271612"],
        0x02B8 => [
            "mw/main.ded18de8aee09a8f8238.js;SHA256=1A9CC3E1E8E28BB827AD17A720A03E6C62BA7A37F27774E8FA1B1B8E827E281F",
            "mw/6737.2463f7361e4d145671a2.js;SHA256=4EF6AFB6402DD50CD6DE07CA96E191F475797903507C82CAE194F0AF63E32ECC",
            "mw/rzDevice25.6339454cb5b2fe587300.js;SHA256=8780AA380D11665A2D551174D162C7278404465772219D0530A29B09E297BC81",
            "ui/static/js/main.cb24c0fc.js;SHA256=C882F2130FC41DC73EDA31A141BA82F8786B84F45992C490CC0DC5AC3EC28DCD"],
        0x02C7 => [
            "mw/main.1f8e0c604f19af3ea24c.js;SHA256=C8C0C794D6D01867CD9C6020869808428B81CB98AE297E46EC700F3B935BFF7E",
            "mw/6737.c63928b0e4fd1b7673b4.js;SHA256=3EF16C0BEB5E8399CDEE51E9995A717E029CDF2125324735440B68A34D2D7B88",
            "mw/rzDevice25.c8da1ead63e6cf002d32.js;SHA256=02C55B78B3EABDCC104D725C64C94CADE500FA78D29713ACE5FEF520D243EBB9",
            "ui/static/js/892.12b29c32.chunk.js;SHA256=FE1298AD9FAAE66301E76B439311F19393E4A46E1F8C5EB42B65350DA88F9100",
            "ui/static/js/main.a649ed49.js;SHA256=4B42EF4995470865B7D02587B85724247B886BDF2376EB6A78DA38BB9B6CBF99"],
        _ => throw new ArgumentOutOfRangeException(nameof(productId)),
    };
}
