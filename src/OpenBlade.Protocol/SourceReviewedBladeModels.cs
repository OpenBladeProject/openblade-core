using System.Collections.Immutable;
using OpenBlade.Contracts;
using static OpenBlade.Contracts.PerformancePreset;
using static OpenBlade.Protocol.SourceReviewedLighting;

namespace OpenBlade.Protocol;

internal enum SourceReviewedLighting
{
    None,
    KeyboardBrightness,
    KeyboardBrightnessAndLogo,
}

/// <summary>An admitted preset. Without a reviewed manual range its fans stay Automatic.</summary>
internal sealed record SourceReviewedPreset(PerformancePreset Preset, FanSpeedRange? ManualFans);

/// <summary>Built-in keyboard effects through the 03/0A setter, which has no effect getter.</summary>
internal sealed record SourceReviewedKeyboardEffects(string Review, bool UpstreamCorroborated);

/// <summary>A Synapse feature that only an unreviewed native vendor DLL writes.</summary>
internal sealed record ObservedVendorFeature(string Feature, string Basis, ImmutableArray<string> Sources);

/// <summary>
/// One model on the shared source-reviewed thermal path. Every value is required and
/// comes from that exact model's own review; none is inherited from another model.
/// </summary>
internal sealed record SourceReviewedThermalPolicy(
    string CommandEvidenceSource,
    ImmutableArray<string> EvidenceSources,
    ImmutableArray<SourceReviewedPreset> Presets,
    bool SupportsMaximumFans,
    bool SupportsCpuBoost,
    bool SupportsGpuBoost,
    bool SupportsOrdinaryExternalPower,
    SourceReviewedLighting Lighting,
    SourceReviewedKeyboardEffects? KeyboardEffects,
    bool SupportsGpuWattageSelector,
    bool SupportsHostGamingMode,
    ImmutableArray<ObservedVendorFeature> ObservedFeatures)
{
    internal byte QueryProfile => 1;
    internal byte MaximumTransactionId => 0x1F;
    internal bool SupportsTurbo => Supports(Turbo);
    internal bool SupportsSilent => Supports(Silent);
    internal bool SupportsBalancedDc => Supports(BatteryBalanced);
    internal bool SupportsBatterySaver => Supports(BatterySaver);
    internal bool SupportsMaximumPower => Supports(MaximumPower);
    internal bool SupportsCustom => Supports(Custom);
    internal bool SupportsGaming => Supports(Gaming);
    internal bool SupportsCreator => Supports(Creator);

    private bool Supports(PerformancePreset preset) => Presets.Any(item => item.Preset == preset);

    /// <summary>The one pinned file with this path up to its build hash, such as <c>mw/main</c>.</summary>
    internal string Pin(string file) => SourceReviewedBladeModels.Pin(EvidenceSources, file);
}

/// <summary>
/// The model rows on the shared source-reviewed thermal path. A row holds facts only;
/// admission, readback, recovery and reviewed exceptions stay in the shared code.
/// </summary>
internal static class SourceReviewedBladeModels
{
    internal const string AmdCpuPowerLimit = "CpuPowerLimit";
    internal const string IntelCpuPowerLimits = "IntelCpuPowerLimits";
    internal const string FirmwareGamingGpuOverclock = "FirmwareGamingGpuOverclock";
    internal const string ObservedVendorWrite = "SynapseSourceObservedOnlyNativeVendorWrite";

    // Pins are source provenance, not installed firmware admission. Their paths are
    // relative to the product folder, whose number is the USB product ID in decimal.
    internal static IReadOnlyList<ExperimentalBladeModel> All { get; } =
    [
        Row("RZ09-0508", "Blade 14 - RZ09-0508", 0x02B6,
            presets: [Fans(Balanced, 2000, 5400), Fans(Turbo, 2000, 5400), Fans(Silent, 2200, 3800), AutomaticFans(BatteryBalanced), AutomaticFans(Custom)],
            batteryProtection: true, maximumFans: true, cpuBoost: true, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [new(AmdCpuPowerLimit, ObservedVendorWrite, ["mw/main", "ui/static/js/main"])],
            pins: [
                "mw/6737.63910b6756fd6d249dc6.js;SHA256=488D72368F0EBFB2A4DD80BE68E8C2BAB8020CBBCC65CA786757FEA79507B997",
                "mw/main.1b1b68e07824e5af9833.js;SHA256=F1AEEAFF4BBDB631B4E66BF8B2B6415FB0EADDF24343A146787B091F89AA7BDC",
                "mw/rzDevice25.06135650b7453937e0e8.js;SHA256=0E5BD5C21DD610E5D889F608B2EBB1D80BFC7CA90237FBBC3A292ADBAF06EF90",
                "ui/static/js/main.415cc878.js;SHA256=C22750AAD6E54EE86E04B3D7F7D7DA520636293C209734358FC26A744D84F6B1",
                "mw/rzDevice25LedMatrix.0f011b08f1cdafea199c.js;SHA256=E60132332EC11942F9FAB607ECC7085220157EE6E701FC03C7FAA4BC40A1B98E",
                "mw/rzDevice25LedMatrixBlade.b65ad2e4cc7347193091.js;SHA256=2D630C25A05AD475E2E382CB653FC281A972DCAD6C2465ECAE387800A4EA0AA2",
                "mw/rzDevice25LedMatrixBlade2.f195d8975ab02884ce66.js;SHA256=2C67D03295574A782387614E2BE285D16976A325A70AF1C4227E054DE83510ED",
                "mw/rzDevice25LedMatrixBladeWattage.a4b526ca0148004c643a.js;SHA256=B808AC85FBFBA3B2BF7C8A0593DD38520DF005D309E66C80A28B7D7122D95EB4"]),
        Row("RZ09-0510", "Blade 16 - RZ09-0510", 0x02B7,
            presets: [Fans(Balanced, 2000, 5200), Fans(Silent, 2000, 4800), Fans(Turbo, 2000, 5400), AutomaticFans(BatteryBalanced), AutomaticFans(Custom)],
            batteryProtection: true, maximumFans: true, cpuBoost: true, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [new(IntelCpuPowerLimits, ObservedVendorWrite, ["mw/main", "mw/6737", "ui/static/js/main"])],
            pins: [
                "mw/6737.7ec91e479ef65c194b6c.js;SHA256=22D359EB7EDA08A9D2F4766EB6898A875A5F009EDB666BA4CD5A0425491AD1DA",
                "mw/main.27df2e7ddab0b6bc34cc.js;SHA256=A12CD7047CC1CF093DBB458D703BA4D18CFE77110F47391B180EA5B33BA5E379",
                "mw/rzDevice25.60bfcef58690c8bb715d.js;SHA256=2D69449422DAC50C23A0EC81A5421CAB178BD04610725273FA67497574195491",
                "ui/static/js/main.65ed4ee5.js;SHA256=74ECA71816B57B4C9BE3F83D3E5D894F95A2050D88FB2DF4B63A5AFFF5271612",
                "mw/rzDevice25LedMatrix.76e9ad52d76940bbf7be.js;SHA256=9F2DE3A4CD127BF010E4AAD81C02A1D0D207B6F5CB7334D7F3822177A5B8A923",
                "mw/rzDevice25LedMatrixBlade.29566ed5280fbcc73b83.js;SHA256=8DF7DC371EECE383F791C206D7E44CBFB0EC98A2500337F634DF3A4A5C39EB93",
                "mw/rzDevice25LedMatrixBlade2.d7fc499124d26b637274.js;SHA256=EC3F8BCA0656F5BBB0872358ACAC387F7A2DFED42C9F5636D651DF1E85F1FF28",
                "mw/rzDevice25LedMatrixBladeWattage.8339706f4c96d35087e4.js;SHA256=BF2C42A139F3AC092A7DF913EBEC56684EE14C07241C6B56A0B276E54B3AD0F5"]),
        Row("RZ09-0509", "Blade 18 - RZ09-0509", 0x02B8,
            presets: [Fans(Balanced, 2200, 5300), Fans(Silent, 2200, 5300), Fans(Turbo, 2900, 5400), AutomaticFans(BatteryBalanced), AutomaticFans(Custom)],
            batteryProtection: true, maximumFans: true, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [new(IntelCpuPowerLimits, ObservedVendorWrite, ["mw/main", "ui/static/js/main"])],
            pins: [
                "mw/6737.2463f7361e4d145671a2.js;SHA256=4EF6AFB6402DD50CD6DE07CA96E191F475797903507C82CAE194F0AF63E32ECC",
                "mw/main.ded18de8aee09a8f8238.js;SHA256=1A9CC3E1E8E28BB827AD17A720A03E6C62BA7A37F27774E8FA1B1B8E827E281F",
                "mw/rzDevice25.6339454cb5b2fe587300.js;SHA256=8780AA380D11665A2D551174D162C7278404465772219D0530A29B09E297BC81",
                "ui/static/js/main.cb24c0fc.js;SHA256=C882F2130FC41DC73EDA31A141BA82F8786B84F45992C490CC0DC5AC3EC28DCD",
                "mw/rzDevice25LedMatrix.9b4ab2e4321a6a556e6f.js;SHA256=8459713BCE0AA2D8F34A5A7C8382AA56DB65384570C12C02ACDBDD554FED40D6",
                "mw/rzDevice25LedMatrixBlade.d8b6805b3fb6452e52ce.js;SHA256=2F26EA7DA86C0504119A4C15C47430048E4C9A581BEB52F85A0847DB264FE4EA",
                "mw/rzDevice25LedMatrixBlade2.4a271d921402284f66f0.js;SHA256=2CF06F137FDC7AFD550D1D6CC8229A37C05CE96D9A9F4223F90E02BC456FF0E5",
                "mw/rzDevice25LedMatrixBladeWattage.522f5c0abf239227310d.js;SHA256=F99EAF5D64598CA475E5700602243520790C8E8E2F7ADCA4C78C85584FF14886"]),
        Row("RZ09-0529", "Blade 18 - RZ09-0529", 0x02C7,
            presets: [Fans(Balanced, 2000, 5200), Fans(Silent, 2000, 4600), Fans(Turbo, 2000, 5400), Fans(MaximumPower, 2000, 5400),
                Fans(Custom, 2000, 5300), Fans(BatteryBalanced, 2000, 5200), AutomaticFans(BatterySaver)],
            batteryProtection: true, maximumFans: false, cpuBoost: true, gpuBoost: true, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [new(IntelCpuPowerLimits, ObservedVendorWrite, ["mw/main", "ui/static/js/892"])],
            pins: [
                "mw/6737.c63928b0e4fd1b7673b4.js;SHA256=3EF16C0BEB5E8399CDEE51E9995A717E029CDF2125324735440B68A34D2D7B88",
                "mw/main.1f8e0c604f19af3ea24c.js;SHA256=C8C0C794D6D01867CD9C6020869808428B81CB98AE297E46EC700F3B935BFF7E",
                "mw/rzDevice25.c8da1ead63e6cf002d32.js;SHA256=02C55B78B3EABDCC104D725C64C94CADE500FA78D29713ACE5FEF520D243EBB9",
                "ui/static/js/892.12b29c32.chunk.js;SHA256=FE1298AD9FAAE66301E76B439311F19393E4A46E1F8C5EB42B65350DA88F9100",
                "ui/static/js/main.a649ed49.js;SHA256=4B42EF4995470865B7D02587B85724247B886BDF2376EB6A78DA38BB9B6CBF99",
                "mw/rzDevice25LedMatrix.69e3b36effe3a85ab0de.js;SHA256=65C1FD97AD41460B8AFE33B08C0F8051D990CAF15DCF40D23930583DBC85664F",
                "mw/rzDevice25LedMatrixBlade.1ac7639291bd0bca2295.js;SHA256=CFD5529379EDE7C7EE0AA9C82A2726840DBB5B0B718C45024D8B7AD7486B7B85",
                "mw/rzDevice25LedMatrixBlade2.d678cb5b99e6382aebe0.js;SHA256=62356152B59E6D172AF8D07677534EBA0BF9DBFEBA973AFE51BEC8437D031FD8",
                "mw/rzDevice25LedMatrixBladeWattage.eb36277c35277a49ce09.js;SHA256=D48002486906EFA165DBC5219F37D810658010EDB5C7B9E61D945EE36A361E97"]),
        Row("RZ09-0370", "Blade 14 - RZ09-0370", 0x0270,
            presets: [Fans(Balanced, 3300, 5400), AutomaticFans(Custom)],
            batteryProtection: false, maximumFans: false, cpuBoost: true, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: new("evidence/source-reviewed-blades/2026-12-03-rz09-0370-keyboard-effects.json", UpstreamCorroborated: true),
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/6737.6b47e5cb8059a1bdacfb.js;SHA256=C36EFB8BD1F15DC65F8C235895EFA5F20A59D71D45BC6D22BF92D88C9C8D79F7",
                "mw/main.c661207b6abe5eb319cb.js;SHA256=50DFF3488639F22BD3890596A047378D14CB52334A49EDDCEDDAFC7EAF0669C2",
                "mw/rzDevice25.1672779ed3e58b9415ca.js;SHA256=F696504C78559A2E04E503F8CF7B069D87F1298BFB767677912CD649EEB49456",
                "ui/static/js/main.2709843a.js;SHA256=48359BAFE13C56156017A81A72E82CEDB3F44BAD5A52BB921D4FBE96E1F1A1FE",
                "mw/rzDevice25LedMatrix.41a9a87e480e7e8e752a.js;SHA256=9BBA49FAE78CF93BB397A4EE76BDD147234C83DA5BFE63FF412A25E2143125CE",
                "mw/rzDevice25LedMatrixBlade.c61a8d4fcda5f10441ea.js;SHA256=9293920B3D6B4065F4539972C8A69E87FF3C79354309F6BA214FA4D8BD430CAF",
                "mw/rzDevice25LedMatrixBlade2.58b0677575a642f3900f.js;SHA256=1D0A0B7FDB95DE34A8D14BB9F3E8C20B3D84E9F68A5D8470BEA5FA8621CEE958",
                "mw/rzDevice25LedMatrixBladeWattage.42a7744269064ea241c2.js;SHA256=A83F5FE396DABF9D5FB1AA1DAF77CC65E0927BE2D23EDDD4CC3A19633AC002F5"]),
        Row("RZ09-0427", "Blade 14 (2022) - RZ09-0427", 0x028C,
            presets: [Fans(Balanced, 3300, 5400), Fans(Silent, 3000, 5400), AutomaticFans(BatteryBalanced), AutomaticFans(Custom)],
            batteryProtection: true, maximumFans: false, cpuBoost: true, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/6737.4b526d5a88f50676de59.js;SHA256=B1A181C2F4A95C1871A5AEEDC5F820DBC991A61A067CB060BAC9ABEBF04EE488",
                "mw/main.825dec01b9aefa0b84ac.js;SHA256=77AD6A8F51278C2950D07AAB3CA4E98EC67001527067F4118F50AF00954EABA1",
                "mw/rzDevice25.ceef38d32121535173d9.js;SHA256=D94B40BB4B1AEDD17C0028A625C28D00D8BC14B26361CBF25133A3CE4E5B0C67",
                "ui/static/js/main.ca1e43bb.js;SHA256=9C640FF7F3359DFB8F8D7AA005DB01336F5C05A4EFB25C219550BA6D05A6C407",
                "mw/rzDevice25LedMatrix.b6323801c081b7493b2b.js;SHA256=9D59660DEE9014DDFFC0EDEE828B402F906320232C37559DFFEA1B5DB1947519",
                "mw/rzDevice25LedMatrixBlade.af4e2a8f0926c1f15907.js;SHA256=DD844382088CD971CD0D831D06221F9F05230083503271BC52C1C5BD9F5BE626",
                "mw/rzDevice25LedMatrixBlade2.032e7086bcdb3c4d6e9d.js;SHA256=96F6D3F024A5217FDCF7C6604D3EDC324CA1C7D0D0DBCF390851CD3B2AC45CC2",
                "mw/rzDevice25LedMatrixBladeWattage.2c379fa5a66007f7b183.js;SHA256=9B07B08CEFCAE9288DCF37BBD65D28B4DEBFCB92F14FE7BC08172F1BD7634447"]),
        Row("RZ09-0421", "Blade 15 (2022) - RZ09-0421", 0x028A,
            presets: [Fans(Balanced, 3400, 5200), Fans(Silent, 2400, 5200), AutomaticFans(BatteryBalanced), AutomaticFans(Custom)],
            batteryProtection: true, maximumFans: false, cpuBoost: true, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightness, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/6737.1cc98c1e1650ffce7912.js;SHA256=8B31CFB0033A9C75F5E6E69D914A3A36BAE0A4944886B5CC6D076329434D1DF9",
                "mw/main.3650e97f35689328d442.js;SHA256=270D5D4E4AF9674D2219EFBE609294DC46E1BAF4E08A14AF32306D4495CB5A98",
                "mw/rzDevice25.33bbbe9e1d2d72bdf1a1.js;SHA256=CEF5D482E96F2833C84998E2FE998D0A41AA7CA4483E4E69156424F76475D513",
                "ui/static/js/main.90e358d5.js;SHA256=06C52972C023B65B11DDF1C379671526E96C68B46105FC3EDCC714F0EF4944B0",
                "mw/rzDevice25LedMatrix.e196c7f06b29ad9b9887.js;SHA256=2594338071860022682DA7363407B8CD204AF8C6196FE979D00AE1BE1F9557BD",
                "mw/rzDevice25LedMatrixBlade.a041b7342ce44c78ec3b.js;SHA256=F0E34A36BC2A09A953835DE05F83C545CF18B11F139C86D0A0055942F8FBEA32",
                "mw/rzDevice25LedMatrixBlade2.71032c5b3b3df82a387d.js;SHA256=E19A44993E93CAC2E79FB0FF9242CCC735A8283344CCDFA57E8E42180B29601E",
                "mw/rzDevice25LedMatrixBladeWattage.a715fa3adc2631c080dc.js;SHA256=70687428706956400D3CB5227E35BB03EFFB13D75E70429E06A94A7369202306"]),
        Row("RZ09-0423", "Blade 17 (2022) - RZ09-0423", 0x028B,
            presets: [Fans(Balanced, 2200, 3800), Fans(Silent, 2200, 3800), AutomaticFans(BatteryBalanced), AutomaticFans(Custom)],
            batteryProtection: true, maximumFans: false, cpuBoost: true, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/6737.003892ae34f5de0292c0.js;SHA256=E8A2CFF2F19A59B8F425E7EC70BFF5873551479560005435E1B04B34F9CC7454",
                "mw/main.8378c0c79039a3f2ba23.js;SHA256=F227CBA8959DFEE0B898077D4CC77651066B7BFFF8CAA20910E9B3946E026AC4",
                "mw/rzDevice25.7ffcfe7d1ddb6103ac44.js;SHA256=A9442C86AB7D8F0549E18016324462A52A040E5578410F296BDF72884A383962",
                "ui/static/js/main.8fce5f78.js;SHA256=FF4ACE62F536DAD8E14A674177638FAC74ED462C74FECC7A42D66B2F3616C254",
                "mw/rzDevice25LedMatrix.91ecd705f076a69cb74b.js;SHA256=40237B74FDC3A2F05F47C05501117EF1E97131C88055614D9A9ED58DAB96EF31",
                "mw/rzDevice25LedMatrixBlade.3d7a6466eb25ba2e5f2d.js;SHA256=66A45A45F7B471426FE41875D2C84E7F0EFD62CCB1066CF3657949B02A163C27",
                "mw/rzDevice25LedMatrixBlade2.82d68898207246f09200.js;SHA256=C92ED2B6966AEEEE991819C291A5E054F9EC04B72D8202C1435A76DBC8219945",
                "mw/rzDevice25LedMatrixBladeWattage.d708c5b081c8f56a50b6.js;SHA256=204DB11C43D4ECFC33EC476A770AC246FB19085A001140582A08831CBE77689D"]),
        // Exact 2019 Pro 17 DMI and product 564 guide establish this profile.
        // Only reviewed thermal HID controls are admitted; native GPU clocks remain outside scope.
        Row("RZ09-0287", "Blade Pro 17 (2019)", 0x0234,
            presets: [Fans(Balanced, 3700, 5200), AutomaticFans(Custom)],
            batteryProtection: false, maximumFans: false, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/main.cd82ad6254565b1185d9.js;SHA256=E8E61CE165B2E724DE80C9FB2F8AA2D6F3D3CF8B89AF0D1F1866C5624A3FD48C",
                "mw/6737.09466ede91c383e63db5.js;SHA256=578C055A626C97F320A8642DDCF6D727EDEC267C02BF4BDF68D9921A7DF92A8F",
                "mw/rzDevice25.c85377977ca9cfdbb0b0.js;SHA256=65C38CDAAFC263682BADF4695C9239DF96FA1F26091274FB4AE0E81C5ACD8C17",
                "mw/rzDevice25LedMatrixBlade.cf43cdc9a0705593c034.js;SHA256=EEF7D6D017DA455DCDB3A283F157256B7BE3FE033BCC589647E24C67BB58217A",
                "ui/static/js/main.c6dfa6fe.js;SHA256=1E832E271629A0B9924BD0E47D9C9B6C71ACA2AEEA49301B8E804AB31A1CD3C3",
                "mw/rzDevice25LedMatrix.07dcd79a57a435233647.js;SHA256=A2B50251DBB0960C41954A3676D7801F800B8370457AA903039E9D64BC039929"]),
        // Owner identity report (issue #1081) gives this exact Windows product
        // name, which its signed BIOS 1.05 DMI table also writes; product 587's
        // manifest binds NormalDriver_PID024bDrv. Its UI keeps Custom CPU at
        // Low/Medium/High (no Boost). See
        // evidence/source-reviewed-blades/2026-12-17-rz09-0313.json.
        // Host Gaming Mode: product 587 declares gamingMode defaults (Windows/Alt+Tab/
        // Alt+F4 flags), its CUSTOMIZE tab offers it and its middleware builds host
        // mappings through getKeyMappingForGameMode, while every firmware Gaming Mode
        // write is gated off (no functionLighting, deviceUI gameMode or OBMSpecs).
        // Function Key Primary stays driver-gated and is not admitted.
        Row("RZ09-0313", "Blade 15 Advanced Model - Late 2019", 0x024B,
            presets: [Fans(Balanced, 3700, 5300), AutomaticFans(Custom)],
            batteryProtection: false, maximumFans: false, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: new("evidence/source-reviewed-blades/2026-12-17-rz09-0313-keyboard-effects.json", UpstreamCorroborated: true),
            gpuWattageSelector: true, hostGamingMode: true, observed: [],
            pins: [
                "mw/main.44e05d7f0ebbdb40eb9a.js;SHA256=2E5B0655443D22022A1A5C846FF4B0FA0E8A8F3013B62E8B6F0CB95431D91070",
                "mw/6737.a82adce336c96a549dd2.js;SHA256=D1E72517062DB2FD408A7E8E2B6A3FF0F8FD29DF7AF31B531F61AAF1970B285A",
                "mw/rzDevice25.3f6122e4198db2aa2c78.js;SHA256=E9D7EEE99E20994ED8216887AE6BE2C72CA738EA1BB915B6FACEBA79648638B3",
                "mw/rzDevice25LedMatrixBlade.eec0b14e04fe602ee0c5.js;SHA256=7C13D26EDE6CC1F3CE112A8E9A5C0F41D8495DD4A4FC34764007B4AD4CBB733C",
                "mw/rzDevice25LedMatrixBladeWattage.b5f439d0fa0860685d12.js;SHA256=D4339BE026ECF9211AB87FD3F727ED1F73AA59A348D51A8274AD7D2375D77066",
                "ui/static/js/main.ae21ac62.js;SHA256=702F526509BF9B213E537B9DC8DEC0933B43343A5E0A8DD037AECD4C443E88E2",
                "mw/rzDevice25LedMatrix.995c8aa6f51ef945c621.js;SHA256=132D3E6C7A1350F2C0FA864EC7B4D474B718EDB9A1E1AFD69C16FEB8AFB1B8FE",
                "mw/3159.b6cd85125aceccf7daf9.js;SHA256=BA152328E5690D8D92FAA8A88429D6C912462C3010F34E2C426CCA4837550025",
                "mw/3689.e78df3c7d066e17b2b44.js;SHA256=4C8B5C441E2C864923E7A3AE34A2D41009EA468CB56B952A7A8351A6F02A27E4"]),
        // The same owner report pairs this exact DMI product with 1532:024C.
        // https://forum.manjaro.org/t/login-screen-not-showing-up-50-of-time-nvidia/83863
        Row("RZ09-0314", "Blade Pro 17 (Fall 2019)", 0x024C,
            presets: [Fans(Balanced, 3700, 5200), AutomaticFans(Custom)],
            batteryProtection: false, maximumFans: false, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/main.aef91a9c8a23c54b3711.js;SHA256=58C8699616E125BE2F8F4FFFD490FFCD632F30EC171898229BA76275701558ED",
                "mw/6737.486962f684c3054bcd0c.js;SHA256=62AC7270B6927323605CDF45D699EA07E48C1063FC6F5642F2FC4ABC6CDD12FA",
                "mw/rzDevice25.c9cde47d1f5b9618158b.js;SHA256=B299E84011BB04545123498F4B17DC0F774CB2560BF21C2F2BE7B9393B416AE5",
                "mw/rzDevice25LedMatrixBlade.a3ca67aee2e5d66c4d8a.js;SHA256=009DA3FDDF6D567F09F5DFFF330FF88F9BC56F11844D72557C3D6DD89C0F5DC2",
                "mw/rzDevice25LedMatrixBladeWattage.6400257deb0580f370f5.js;SHA256=A0F2E3A06ABE8BFBABE561F5808BDA5B175857E8C38D8E0460B74D149BF0D330",
                "ui/static/js/main.5ff20197.js;SHA256=2FA82D9AC334FF3453E73676CEDBA0532093C90BDE0B0F9030EE57A47CC707A0",
                "mw/rzDevice25LedMatrix.16e169229a175ac38a8c.js;SHA256=F22899E74898C2007C53BA61A64F474297527123CA600680E902D37DDEF0DA9E"]),
        // Exact Mid 2021 model source exposes CPU Boost 3 and GPU levels 0-2 on AC.
        Row("RZ09-0409", "Blade 15 Advanced Model (Mid 2021) - RZ09-0409", 0x0276,
            presets: [Fans(Balanced, 3400, 5200), AutomaticFans(Custom)],
            batteryProtection: false, maximumFans: false, cpuBoost: true, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: new("evidence/source-reviewed-blades/2026-12-02-rz09-0409-keyboard-effects.json", UpstreamCorroborated: false),
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/main.6098ef0f83a9cd1c24a9.js;SHA256=57D83A4D3928BE973205AF873268D65662A1833452165EA8199F816D27BAB51B",
                "mw/6737.71d0d0b36aad77ffb446.js;SHA256=80A872631CBD5E16F713467DA13B9B7D76889487E22A6CE3DB854A15E1631558",
                "mw/rzDevice25.7fc62fb8a269279f7b9e.js;SHA256=940EE59B6B034BEE82B77779323617F817D8D400F7BF526058BFD10CDC1568BA",
                "mw/rzDevice25LedMatrixBlade.5258f7f0a1f14ad07643.js;SHA256=494AD54804E7DBFB10CA6D405EB4A307B6DDF614BC5013C01280135E4CAA972F",
                "mw/rzDevice25LedMatrixBladeWattage.cb42c79fefbfdc6d1216.js;SHA256=E75F29F664214B9F08295F22CBDB2B75614E0D0240B0D0044E18DE2ED1621325",
                "ui/static/js/main.64a01e0e.js;SHA256=1C5A6D450F5E544FE8855FFF92D95BC3ABCE2697574CC58D37AA76817D9F95E5",
                "mw/rzDevice25LedMatrix.0bdbcce58345eb489009.js;SHA256=CAFDC975CC5A5E1B69EE0145B84B91B52EF6AFDABE19BF2B481067A58A3B8279"]),
        // Three linuxhw DMI reports give this exact product. Product 633 (Dana17-7)
        // runs the same normalized command, policy and LED modules as product 630,
        // with its own 2300-4300 RPM fan bounds and CPU Boost selector.
        // See evidence/source-reviewed-blades/2026-12-05-rz09-0406.json.
        Row("RZ09-0406", "Blade 17 (Mid 2021) - RZ09-0406", 0x0279,
            presets: [Fans(Balanced, 2300, 4300), AutomaticFans(Custom)],
            batteryProtection: false, maximumFans: false, cpuBoost: true, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: new("evidence/source-reviewed-blades/2026-12-05-rz09-0406-keyboard-effects.json", UpstreamCorroborated: false),
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/main.e2f29f1598d49b9bac9f.js;SHA256=D944932507690059898A27D31E2AC2F10343CC7794A9E665125D5C438115B694",
                "mw/6737.41eb8b9f8987ef97d5bf.js;SHA256=3D06553385941233BC09315438E33653B93154B7E31EA69E18C8B3CF1045B147",
                "mw/rzDevice25.5079399440268029b181.js;SHA256=D422886A84836D3B7FF4288B9398091AB7C070EF7F2967CF58CDF34E2F0B7A1C",
                "mw/rzDevice25LedMatrixBlade.1d07e020522b6a26096a.js;SHA256=A47F3E25DA74A16417070B1B9A9C1C01C48DC66DC08A28B20F0CD40479F6FFB9",
                "mw/rzDevice25LedMatrixBladeWattage.e9fcab63cca8685c9d42.js;SHA256=FB62FF97EE0DAEE11F1B189F3F4B9934D75DF3CCC3CF9DDB860BFC6FE6337F3D",
                "ui/static/js/main.73fc8102.js;SHA256=9093F93C8801E56A78BD6FFF2CD98A48B11D73C0E5CDDE9A0AF988682EACD308",
                "mw/rzDevice25LedMatrix.8c27f668c8c91e1ab774.js;SHA256=0998708CE00DD8671E361734CA9E62F1B6C3A7E466D54C808938F23D43E3B3C0"]),
        // CPU Boost requires an EC update; no readable exact-model EC admission is established.
        Row("RZ09-0330", "Blade 15 Advanced Model (Early 2020) - RZ09-033", 0x0253,
            presets: [Fans(Balanced, 3700, 5300), AutomaticFans(Custom)],
            batteryProtection: false, maximumFans: false, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [],
            pins: [
                "mw/6737.6a4f810f43bf4dd7ea5d.js;SHA256=AC6F2091BC3ABE952B1AA7D8F156F2C6859E3195112A06D15AA03BB41FA81F6A",
                "mw/main.11dfb9173b8a1c795ffd.js;SHA256=95A5CB17A346AC87CBF033E734EC18955E8B42BBFD572B666AAED36FBB3342D1",
                "mw/rzDevice25.1dbf16d259718708f12a.js;SHA256=ED1BEF8C07D7E5BBFEEFE235179B351B85BFAE6F1BCC3A0A131F7A99BB157E1C",
                "mw/rzDevice25LedMatrixBladeWattage.372543c0af163eb3248d.js;SHA256=E2212888DAC1E9026061079E38464221F38E72A17B71EE059902C6065851FE3F",
                "mw/rzDevice25LedMatrixBlade.79a5d89deb2d7a89f414.js;SHA256=5DABD32211A6FD805ADF1FD5DA0921CDA6D269A43A6A2B4E1CB4EA803BD92A8E",
                "mw/rzDevice25LedMatrix.c2826f7990981b78f559.js;SHA256=D24550DC01703E0BF6E17BA971DA7EB877A9AFDF45F0E15407E432F68C116CC7",
                "ui/static/js/main.cb0bb66b.js;SHA256=F18BBCF3BB5A24FEC8272213DE8AA93E55FFA8E9952F90F5556C3DE62E79EE08"]),
        // Only typed HID thermal presets; vendor native GPU clock changes are not admitted.
        Row("RZ09-0351", "Blade 15 Base Model (Late 2020)", 0x0268,
            presets: [Fans(Balanced, 3600, 5200), Fans(Gaming, 3600, 5200), Fans(Creator, 3600, 5200)],
            batteryProtection: false, maximumFans: false, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightness, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [new(FirmwareGamingGpuOverclock, ObservedVendorWrite + "WattageModuleUnpinned", ["mw/main", "mw/rzDevice25"])],
            pins: [
                "mw/2592.2faacaabe55016689a38.js;SHA256=D7C0644CA124900DB2A57812E85CF94C0C75A75ACE11CAB903B11A81438B4B92",
                "mw/main.f9ef043eaf3feceba719.js;SHA256=ABC074EB488E0848E4751D8417D6B3EF3BA02FAC06C9C98ED32B5E1E1350B2C7",
                "mw/rzDevice25.9c9299b0f9660c882e16.js;SHA256=330835150F88BC505B181EAC4828506750CD7365F9F4CB242437CF3CFC133A24",
                "mw/rzDevice25LedMatrixBladeWattage.f57ee707817ebfa7e2d8.js;SHA256=51BC8EF2FEFDA5FE8263E26F175F20B25BF0703CF0EEA8E9DE0D7B8AB1959426",
                "ui/static/js/main.700be592.js;SHA256=A802348F6BA596483A820A90D583C3680903C74AEB1CCB559174CBEB47C0E2F2",
                "mw/rzDevice25LedMatrix.4c26238bf2faca60f170.js;SHA256=90578F207DC08DFD31291281D4381E442426757900A061FAAA97D9ABAFD99D8B",
                "mw/rzDevice25LedMatrixBlade.4495de9ea9ea03b9e8de.js;SHA256=3B48422C14BDC098904459710AF66336429EC4350623C197A6994CCC4433D4C9"]),
        // Four linuxhw DMI reports give this exact product; product 623 (Dana6)
        // ships PID026fDrv. Its command and LED modules match reviewed 582 code.
        // See evidence/source-reviewed-blades/2026-11-29-rz09-0369.json.
        Row("RZ09-0369", "Blade 15 Base Model (Early 2021) - RZ09-0369", 0x026F,
            presets: [Fans(Balanced, 4200, 5400), Fans(Gaming, 4200, 5400), Fans(Creator, 4200, 5400)],
            batteryProtection: false, maximumFans: false, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightness, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [new(FirmwareGamingGpuOverclock, ObservedVendorWrite, ["mw/rzDevice25LedMatrixBladeWattage", "mw/rzDevice25"])],
            pins: [
                "mw/6737.ff6dcfb3dd299809a036.js;SHA256=B4196CA740BD2443DC4AFC33C6F04BF9A9FCA98818BCE9720C4F1409FAB8C877",
                "mw/main.9b9ff20720f2649dd2c3.js;SHA256=494241CE0F86D80735DFE8121660892BD2B5848F2C0E3F778E9DBEA06FB166A2",
                "mw/rzDevice25.760fb43cfc54781c4bcb.js;SHA256=502FFA07ABFB482DCF1BB749CA42CE16BA78F4A7393B55701E11AF68F0D761B5",
                "mw/rzDevice25LedMatrixBladeWattage.37814d1f55b912fab44f.js;SHA256=D2FF51D5923BE5453A22A1ED91B13FDDA709AAA22D0AF6EE8E5BC26108C70E6B",
                "ui/static/js/main.dc8e0034.js;SHA256=8BC9F16B99077E69D9AB8C383E1483055CFB10FAD1160C1BC66045CF80B3BE4D",
                "mw/rzDevice25LedMatrix.2380cb0164529ea7f623.js;SHA256=DF4E0C1E7459C60217B5709B71E232EFC8FFCE499EE3D8784648F20B46223B3A",
                "mw/rzDevice25LedMatrixBlade.d876e81de1dfce7ad87a.js;SHA256=CC61BCF79039F7E63464131A13C6897233C1A74DAA0F3AF60CCFD57AE405D828"]),
        // RZ09-0301 is Mid 2019 Advanced (Razer answer 1580). Product 581
        // explicitly admits ordinary and Mercury editions; the original Mid 2019
        // Advanced owner report corroborates 0245 (OpenRGB issue 199).
        // Its GPU "wattage" selector independently uses the same bounded 0D/07
        // bytes as advanced levels. Vendor DLL GPU clocks remain unadmitted.
        Row("RZ09-0301", "Blade", 0x0245,
            presets: [Fans(Balanced, 3700, 5300), AutomaticFans(Custom)],
            batteryProtection: false, maximumFans: false, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightnessAndLogo, keyboardEffects: null,
            gpuWattageSelector: true, hostGamingMode: false, observed: [],
            pins: [
                "mw/main.450b813b36b314f7abf0.js;SHA256=F7A863CF5E95D94539ABD3F4C29076E1710901B5D02624EFDC0275265C651D7A",
                "mw/6737.f49b9965ecd5cf011e43.js;SHA256=5B11C5CD3E26BBD74DAC7A98413AB31315DAFEFAD5B783DBF0CF014E6A33D017",
                "mw/rzDevice25.f668146da6ee1d0b3b6c.js;SHA256=8459C76B984DDF5894CC7C7E00A40B76EEDE5E32D65DF2F7D6D75A541C36DAC7",
                "mw/rzDevice25LedMatrixBladeWattage.09358e38f5994093ae20.js;SHA256=EB94694DBB49AE38AD1837AC926D3D78515F9F501B249B68FE48C200250036F5",
                "ui/static/js/main.98cf2efe.js;SHA256=C29CE6F4E66E5658B9B7FC4443AE27057EFA4C06DF3A96F6C0E70B79E712DB85",
                "mw/rzDevice25LedMatrix.dadaa67383371e256a18.js;SHA256=BEB240485210034445236483B1226DBCCEC67A5C8AB216C9CF976B57F604A1E6",
                "mw/rzDevice25LedMatrixBlade.211294bf38840fcb516b.js;SHA256=7F25B39B209807B8582E30717B90129AAB0B3B20B01DE5B0465C2819D4FD99DF",
                "mw/3159.f364bf525336e07016a6.js;SHA256=9099AB575124FDDCE557262C2D6DD4A67F872F678127D89AFBE8DF8781A4EDDF",
                "mw/3689.30a0792a28654ef8ef1c.js;SHA256=E9CFC508E4D6C81671C7A57081DA3DD640398B191AF87B761A17CCDF04B0440C"]),
        // The exact DMI name and product 582 guide jointly identify RZ09-0300.
        Row("RZ09-0300", "Blade 15 Mid 2019-Base", 0x0246,
            presets: [Fans(Balanced, 3500, 5500), Fans(Gaming, 3900, 5500), Fans(Creator, 3900, 5500)],
            batteryProtection: false, maximumFans: false, cpuBoost: false, gpuBoost: false, ordinaryExternalPower: true,
            lighting: KeyboardBrightness, keyboardEffects: null,
            gpuWattageSelector: false, hostGamingMode: false, observed: [new(FirmwareGamingGpuOverclock, ObservedVendorWrite, ["mw/rzDevice25LedMatrixBladeWattage", "mw/rzDevice25"])],
            pins: [
                "mw/6737.3d32e8efb681572a4d05.js;SHA256=EFFE1404E33611F8B26AA248B64A7B25A1F9283217BE1CC5C85DEEC98AB10B6E",
                "mw/main.c9ac81170313d8740ddc.js;SHA256=EAEE32B144B086165E43FC97446378D22919FB19360826028A0434B03D7190C4",
                "mw/rzDevice25.56d11fe9830f93920735.js;SHA256=A5F75408C2D859ACF0F3418B950989271E98DFEE5056DD17DCA6BA5557FDD4C6",
                "mw/rzDevice25LedMatrixBladeWattage.45c847b37f79a031cbaf.js;SHA256=71D91DFF87CB617384535C5DEC4643A2CC551C3CDE63EE691A29D7282FF96AB2",
                "ui/static/js/main.6ce6c0b6.js;SHA256=B4BEB1A616F01AE0F9DD29741B6AE6A66ED794CD2E109C92E57D9BBF232FDF1F",
                "mw/rzDevice25LedMatrix.e2382008c1993f0aa740.js;SHA256=A679866CD21F4F47E645C495F5026C3083A2E163E98F64898FC869C2EC995EAF",
                "mw/rzDevice25LedMatrixBlade.a4db46356fdb831037e2.js;SHA256=B43A923BCF590E180CBF7E1F8143CD9F3E4F96FE1045E690E924D3CE7D13EB9C"]),
    ];

    private static SourceReviewedPreset Fans(PerformancePreset preset, int minimumRpm, int maximumRpm) =>
        new(preset, new(minimumRpm, maximumRpm, 100));

    private static SourceReviewedPreset AutomaticFans(PerformancePreset preset) => new(preset, null);

    internal static string Pin(ImmutableArray<string> pins, string file) => pins.Single(pin => pin.Contains($"/{file}."));

    private static ExperimentalBladeModel Row(string number, string name, ushort product,
        ImmutableArray<SourceReviewedPreset> presets, bool batteryProtection, bool maximumFans, bool cpuBoost, bool gpuBoost,
        bool ordinaryExternalPower, SourceReviewedLighting lighting, SourceReviewedKeyboardEffects? keyboardEffects,
        bool gpuWattageSelector, bool hostGamingMode, ImmutableArray<ObservedVendorFeature> observed,
        ImmutableArray<string> pins)
    {
        ImmutableArray<string> sources =
            [.. pins.Select(pin => $"https://apps.razer.com/synapse/products/{product}/{pin}")];
        string main = Pin(sources, "mw/main").Split(';')[0];
        return new(number, name, product, batteryProtection, main, main,
            new(Pin(sources, "mw/rzDevice25"), sources, presets, maximumFans, cpuBoost, gpuBoost, ordinaryExternalPower,
                lighting, keyboardEffects, gpuWattageSelector, hostGamingMode,
                [.. observed.Select(feature => feature with
                {
                    Sources = [.. feature.Sources.Select(file => Pin(sources, file)),
                        ExperimentalBladePort.ObservedFeaturesReview],
                })]));
    }
}
