using System.Globalization;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using OpenBlade.Contracts;

namespace OpenBlade.Contracts.Tests;

public sealed class IpcWireShapeManifestTests
{
    [Fact]
    public void RequestAndServerFrameShape_MatchesProtocolKeyedGoldenHash()
    {
        string manifest = CreateManifest(typeof(ServiceRequest), typeof(ServiceServerFrame));
        string actualHash = Convert.ToHexString(
            SHA256.HashData(Encoding.UTF8.GetBytes(manifest)));
        Assert.Contains(
            "derived getStatus=OpenBlade.Contracts.GetStatusRequest",
            manifest,
            StringComparison.Ordinal);
        Assert.Contains(
            "property vbiosGpuName:System.String default=\"Unavailable\"",
            manifest,
            StringComparison.Ordinal);
        Assert.Contains("property controlsKeyboardEffect:System.Boolean member ignore=WhenWritingDefault", manifest, StringComparison.Ordinal);
        Assert.Contains("property supportsBreathingColorSelection:System.Boolean member", manifest, StringComparison.Ordinal);
        Assert.Contains("property supportsWaveDirectionSelection:System.Boolean member", manifest, StringComparison.Ordinal);
        Assert.Contains("property blade18KeyboardLayoutId:System.Byte? member", manifest, StringComparison.Ordinal);
        Assert.Contains("property blade14KeyboardEdition:System.Byte? member", manifest, StringComparison.Ordinal);
        Assert.Contains("property hostManagedLaptopControls:System.Collections.Generic.IReadOnlySet<OpenBlade.Contracts.OneShotLaptopControl> member", manifest, StringComparison.Ordinal);
        Assert.Contains("property keyboardEffectReadbackUnavailable:System.Boolean member ignore=WhenWritingDefault", manifest, StringComparison.Ordinal);
        Assert.Contains("property fanSpeedRangesByPerformancePreset:System.Collections.Generic.IReadOnlyDictionary<OpenBlade.Contracts.PerformancePreset,OpenBlade.Contracts.FanSpeedRange> member", manifest, StringComparison.Ordinal);
        Assert.Contains("derived setFanStopMode=OpenBlade.Contracts.SetFanStopModeRequest", manifest, StringComparison.Ordinal);
        Assert.Contains("derived setFanStopSettings=OpenBlade.Contracts.SetFanStopSettingsRequest", manifest, StringComparison.Ordinal);
        Assert.Contains("derived resumeAutomaticFanStop=OpenBlade.Contracts.ResumeAutomaticFanStopRequest", manifest, StringComparison.Ordinal);
        Assert.Contains("property settings:OpenBlade.Contracts.FanStopSettings required", manifest, StringComparison.Ordinal);
        Assert.Contains("property fanStopStatus:OpenBlade.Contracts.FanStopStatus member", manifest, StringComparison.Ordinal);
        Assert.Contains("derived setCpuTuning=OpenBlade.Contracts.SetCpuTuningRequest", manifest, StringComparison.Ordinal);
        Assert.Contains("derived observeCpuTuning=OpenBlade.Contracts.ObserveCpuTuningRequest", manifest, StringComparison.Ordinal);
        Assert.Contains("derived restoreCpuTuning=OpenBlade.Contracts.RestoreCpuTuningRequest", manifest, StringComparison.Ordinal);
        Assert.Contains("property cpuTuning:OpenBlade.Contracts.CpuTuningStatus", manifest, StringComparison.Ordinal);
        string? expectedHash = OpenBladeIpc.ProtocolVersion switch
        {
            47 => "182C004C3E7FBAFF946EAE2C1CFD6AE86D219A094E9DBC3BEF5A0F800D41F3D1",
            48 => "58A76CD37F81343893C4BF353FEFB02DA5024F1484F98E5D1A1B0EE9F5BC67DF",
            49 => "AEB6AE376C2B39226D3691F3BF2A1E6A3556A45D3351B4E1D4F6B268B51DE087",
            50 => "601FA69AF976662250CCB9D4A9106E4CFE19707314F30A9C9C3540ED818A8F08",
            51 => "FFF27DD55DC614DBFD87C8E34C24F3B942B8F703E8A08D1DF347388EF974014F",
            52 => "678EBF2E077E92A82B7EF989CC32CA82D9B470925C0A7F67FD3F540A9F9E101E",
            53 => "945880E821FDFE1E21EC91E6976458D2EF491186482AD5E5E89954AE3726BBEC",
            54 => "DB989B48B5D11963D3920F4FDB3596903BAE129E5E80E43816D44428D90D7F07",
            55 => "E4B7D20F94C5CA606D23FAAAF3D1067B6AEB0B1654DE35D803DC4A03A264D508",
            56 => "20B1A7546D7244A46C8C84231C733A5A4B011FB63C1A5BD4138924C647B2551B",
            57 => "83418931918B102325CA71E2CB7A531B8C962EC4D09C624C11452590E2878EA9",
            58 => "0C102CB46ED625A92793ADD69ACBF5729AA7A2F77CE12A368FABF0754128B96A",
            59 => "DD8A55A0FE893A4F467D6DF4309B6F418C7AC83CE6667DC450394135A6905532",
            60 => "22C6B28A38E5DE7F74B1F60C2F9916422F5A63B5CF5CFB1FCC96827A2678A860",
            61 => "C3F0F4511480412F4824E3ED87C513B4AA75AC4E4D2451A2032E7398B96AE107",
            62 => "3B33107AAA562645CFC79B87AFDF660BF99A3D63532443783CAFC9693ABC11D7",
            63 => "B72B084B5713FF350E1180DF6B229276BDC86B14AE2ECB9A70EEBCD327146E78",
            64 => "F776B07EA356740DADEDD24F9107C228CAD7F3FFCE74D473312BBC07F9E8BA9D",
            65 => "9419E7F0E4F65585253EAD861401497BA5EFB6CAFFF7A7157F8EE3C46E98FAEF",
            66 => "F66EE64CBD3ACD3625F27D02A1A2E8FF3AA4EEB924EB7DB14D07A79539C626DF",
            67 => "1EAED39617D6E797FD3A09E5D157916D5B3D39039D6080FC0C03C9C4A311F6F4",
            68 => "79120BCCE7C872000361FFFC9926D94DAFE9E7255522F067A2BFCE849DAD37BA",
            69 => "678062B10DF54DF104AA03EE140ECD257F0FB0E803109EFF18DB8032A53B6444",
            70 => "8832DA678DB56557D44A0E18B1E1FFED5C309B0FFE9E2C292AFF835605BA7BCE",
            71 => "CD9937FF17832D938965E17CB09F0A07451306925DFEFC1DC0CB28ABD12E1F44",
            // Protocol 72 changes only the diagnostic-response transport bound; the JSON shape is unchanged.
            72 => "CD9937FF17832D938965E17CB09F0A07451306925DFEFC1DC0CB28ABD12E1F44",
            // Protocol 73 appends Turbo=6/MaximumPower=7/Gaming=8/Creator=9 and their optional Windows power-mode associations.
            73 => "93C291B7F811B3094DED568A375C1AEA9739A2C93A4699A5616018CC35C81A08",
            // Protocol 74 adds typed live CPU operations to the protocol 73 shape.
            74 => "6D8B3D1A749E2B3F52F3990AE1383FC2CA052515198F8996B73863581FE3A45A",
            // Protocol 75 adds optional independent lighting intent/readback and a bounded typed request.
            75 => "646E0ADEA4D0038513194BFF2D6157AD3D329ACC0CF0A7D9DD2E784977437FFD",
            // Protocol 76 adds source-backed cooling-pad operations and status.
            76 => "6259E2AF01F7E0351B5B9D98846046F14345DEFB0BA173DBEC8E7FB5577EB8DD",
            // Protocol 78 combines main CPU/cooling-pad/lighting contracts with Fan Stop policies.
            78 => "14F86C7DF2AB4C48E745B97A30D859835582B25A1DD149E570555FCDC73A4DF7",
            // Protocol 79 distinguishes source-reviewed Fan Stop from physical trials.
            79 => "9CCDE658405F2DA4E58E6D4FF00D5B2A9F5562974BE2AF74DDE53E848B45431D",
            // Protocol 80 admits the RZ09-0530 layout string; JSON fields and types are unchanged.
            80 => "9CCDE658405F2DA4E58E6D4FF00D5B2A9F5562974BE2AF74DDE53E848B45431D",
            // Protocol 81 adds explicit keyboard-effect intent for hybrid lighting controls.
            81 => "E4913F08C67EFFEF1B442726373F4957D1A8B982375F793C9E4F015505ED503F",
            // Protocol 82 admits 5500-RPM intent and separates observed per-preset limits.
            82 => "D9ECA197B716E9ADE515C854380082D06DB12ED0B7BC1F3716148B8AEFA894E2",
            // Protocol 83 separates positive Windows AC presence from adapter classification.
            83 => "C29F478A17D06E6EDD3F69F1A6EAC11FAAEA3B89186B043F7ABB95761C294EC6",
            // Protocol 84 combines RZ09-0529 lighting zones with current-main contracts.
            84 => "7698A5B8C9679FCDE35762221E1DBD8A31E92086588511320CB0D5D87473D306",
            // Protocol 85 adds the cooling-pad Auto fan mode and CoolingPadSettings.AutoProfile.
            85 => "A471FE3A7AD4994630D5137AB901C3599358B1546ED1797B4A4E7E0B4203CEB3",
            // Protocol 86 adds the HyperBoost Turbo base-mode slot and entry restriction.
            86 => "450C7529BFF97066D3CE0478544FEB808A540D20A2E1C7B7C66CEE686A42F590",
            // Protocol 87 adds the advisory Windows Dynamic Lighting report and status.
            87 => "CB77D50C4764B3E1792C3EF11DB825E8F7FA65D8A63D64CF479F9D41B65B231B",
            // Protocol 88 adds Intel CPU power limits, firmware Gaming GPU overclock and local dimming.
            88 => "30A176D7BA27B101AD4317681A16B3AC3419096E239F9A4050F93E5046D60E30",
            // Protocol 89 adds the RZ09-0530 keyboard-MCU edition for regional key maps.
            89 => "DF84C6FAB3E8A12689F1F0CFC6AFECFC75A1411F8BA10B51757DE3FF5C931DE3",
            // Protocol 90 reports cooling-pad lighting left in place while OpenBlade controls the fan.
            90 => "5272DE3A5FC984CA2D9E78FB756E1667E07D26C7A11B1AAE61794E63E5B87BCE",
            // Protocol 91 reports keyboard effects that have no firmware readback (RZ09-0370).
            91 => "DE09D4A668CFE07994C19270C9668E9711E35E190029194BA5076526B783D52A",
            // Protocol 92 adds cooling-pad settings to power and application profiles.
            92 => "16018C344FB571E7C1AD4CB1DA5D46749F48CE730D606C422AE1D54A2D7D2198",
            // Protocol 93 adds the read-only firmware GPU mode and native panel mode readouts.
            93 => "29127152A437C5080B84BE0AF1C8B7E77744B278C344564BC05996E9423677B2",
            // Protocol 94 admits GPU Boost in Custom levels; JSON fields and types are unchanged.
            94 => "29127152A437C5080B84BE0AF1C8B7E77744B278C344564BC05996E9423677B2",
            // Protocol 95 adds ServiceStatusSnapshot.ControlsOffReason with its enum, and
            // applySettingsAfterSetAside, which answers RecordsSetAside.
            95 => "304C7391D45104CA64C0D2F88DE0A83B111C3D24C0A1EBD532F6288B6BE56FDF",
            _ => null,
        };

        Assert.True(
            expectedHash is not null,
            $"IPC protocol {OpenBladeIpc.ProtocolVersion} has no reviewed wire-shape golden. " +
            $"Review the manifest and add its hash: {actualHash}\n{manifest}");
        Assert.True(
            string.Equals(expectedHash, actualHash, StringComparison.Ordinal),
            $"IPC wire shape changed without a protocol-keyed golden update. " +
            $"If the change is intentional, bump the protocol, review this manifest, and " +
            $"record hash {actualHash}.\n{manifest}");
    }

    private static string CreateManifest(params Type[] roots)
    {
        var discovered = new HashSet<Type>();
        foreach (Type root in roots)
        {
            DiscoverContractTypes(root, discovered);
        }

        var lines = new List<string>();
        foreach (Type type in discovered.OrderBy(FormatType, StringComparer.Ordinal))
        {
            lines.Add($"type {FormatType(type)}");
            if (type.IsEnum)
            {
                foreach (string name in Enum.GetNames(type).Order(StringComparer.Ordinal))
                {
                    object value = Enum.Parse(type, name);
                    lines.Add(
                        $"  enum {name}={Convert.ToInt64(value, CultureInfo.InvariantCulture)}");
                }
            }

            JsonPolymorphicAttribute? polymorphic =
                type.GetCustomAttribute<JsonPolymorphicAttribute>();
            if (polymorphic is not null)
            {
                lines.Add(
                    $"  discriminator {polymorphic.TypeDiscriminatorPropertyName ?? "$type"}");
                foreach (JsonDerivedTypeAttribute derived in type
                    .GetCustomAttributes<JsonDerivedTypeAttribute>()
                    .OrderBy(
                        attribute => attribute.TypeDiscriminator?.ToString(),
                        StringComparer.Ordinal))
                {
                    lines.Add(
                        $"  derived {derived.TypeDiscriminator}={FormatType(derived.DerivedType)}");
                }
            }

            ConstructorInfo? constructor = GetSerializationConstructor(type);
            foreach (PropertyInfo property in GetSerializableProperties(type)
                .OrderBy(GetJsonPropertyName, StringComparer.Ordinal))
            {
                string requirement = GetRequirement(property, constructor);
                JsonIgnoreAttribute? ignore = property.GetCustomAttribute<JsonIgnoreAttribute>();
                string ignoreCondition = ignore is null
                    ? string.Empty
                    : $" ignore={ignore.Condition}";
                lines.Add(
                    $"  property {GetJsonPropertyName(property)}:{FormatType(property.PropertyType)} " +
                    $"{requirement}{ignoreCondition}");
            }
        }

        return string.Join('\n', lines) + '\n';
    }

    private static void DiscoverContractTypes(Type type, ISet<Type> discovered)
    {
        type = Nullable.GetUnderlyingType(type) ?? type;
        if (type.IsArray)
        {
            DiscoverContractTypes(type.GetElementType()!, discovered);
            return;
        }

        if (type.IsGenericType)
        {
            foreach (Type argument in type.GetGenericArguments())
            {
                DiscoverContractTypes(argument, discovered);
            }
        }

        if (!string.Equals(
                type.Namespace,
                typeof(ServiceRequest).Namespace,
                StringComparison.Ordinal)
            || !discovered.Add(type))
        {
            return;
        }

        foreach (JsonDerivedTypeAttribute derived in
            type.GetCustomAttributes<JsonDerivedTypeAttribute>())
        {
            DiscoverContractTypes(derived.DerivedType, discovered);
        }

        foreach (PropertyInfo property in GetSerializableProperties(type))
        {
            DiscoverContractTypes(property.PropertyType, discovered);
        }
    }

    private static IEnumerable<PropertyInfo> GetSerializableProperties(Type type) =>
        type.GetProperties(BindingFlags.Instance | BindingFlags.Public)
            .Where(property =>
                property.GetMethod?.IsPublic == true
                && property.GetIndexParameters().Length == 0
                && property.GetCustomAttribute<JsonIgnoreAttribute>()?.Condition
                    != JsonIgnoreCondition.Always);

    private static ConstructorInfo? GetSerializationConstructor(Type type)
    {
        ConstructorInfo[] constructors = type.GetConstructors(BindingFlags.Instance | BindingFlags.Public);
        ConstructorInfo[] attributed = constructors
            .Where(constructor => constructor.GetCustomAttribute<JsonConstructorAttribute>() is not null)
            .ToArray();
        if (attributed.Length == 1)
        {
            return attributed[0];
        }

        ConstructorInfo? parameterless = constructors.SingleOrDefault(
            constructor => constructor.GetParameters().Length == 0);
        return parameterless ?? (constructors.Length == 1 ? constructors[0] : null);
    }

    private static string GetRequirement(
        PropertyInfo property,
        ConstructorInfo? constructor)
    {
        if (property.GetCustomAttribute<JsonRequiredAttribute>() is not null)
        {
            return "required";
        }

        ParameterInfo? parameter = constructor?.GetParameters().SingleOrDefault(candidate =>
            string.Equals(candidate.Name, property.Name, StringComparison.OrdinalIgnoreCase));
        if (parameter is null)
        {
            return "member";
        }

        return parameter.HasDefaultValue
            ? $"default={FormatDefault(parameter.DefaultValue)}"
            : "constructor-required";
    }

    private static string GetJsonPropertyName(PropertyInfo property) =>
        property.GetCustomAttribute<JsonPropertyNameAttribute>()?.Name
        ?? JsonNamingPolicy.CamelCase.ConvertName(property.Name);

    private static string FormatDefault(object? value) => value switch
    {
        null => "null",
        string text => JsonSerializer.Serialize(text),
        bool boolean => boolean ? "true" : "false",
        Enum enumeration => Convert.ToInt64(enumeration, CultureInfo.InvariantCulture)
            .ToString(CultureInfo.InvariantCulture),
        IFormattable formattable => formattable.ToString(null, CultureInfo.InvariantCulture),
        _ => value.ToString() ?? string.Empty,
    };

    private static string FormatType(Type type)
    {
        Type? nullable = Nullable.GetUnderlyingType(type);
        if (nullable is not null)
        {
            return $"{FormatType(nullable)}?";
        }

        if (type.IsArray)
        {
            return $"{FormatType(type.GetElementType()!)}[]";
        }

        if (!type.IsGenericType)
        {
            return type.FullName ?? type.Name;
        }

        string name = type.GetGenericTypeDefinition().FullName
            ?? type.GetGenericTypeDefinition().Name;
        int arityMarker = name.IndexOf('`', StringComparison.Ordinal);
        if (arityMarker >= 0)
        {
            name = name[..arityMarker];
        }

        return $"{name}<{string.Join(',', type.GetGenericArguments().Select(FormatType))}>";
    }
}
