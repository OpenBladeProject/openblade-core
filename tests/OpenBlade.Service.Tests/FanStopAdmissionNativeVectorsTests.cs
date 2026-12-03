using System.Runtime.InteropServices;
using System.ServiceProcess;
using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.Win32;
using OpenBlade.Contracts;
using OpenBlade.FanStop;
using OpenBlade.FanStop.Guardian;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native guardian admission decisions
// (rust/crates/openblade-domain/src/fan_stop/admission) are pinned against
// managed WindowsHostIdentitySource, So6120WindowsSupervisedMetadata,
// So6120SupervisedAdmission and So6120ServiceModelAdmission over scripted
// sources. No row reads the live registry, SMBIOS, SCM, session, power, a
// file or a device. This lives in Service.Tests because only this project
// compiles the Guardian's So6120ServiceAdmissionPolicies.cs.
public sealed class FanStopAdmissionNativeVectorsTests
{
    private const string Vectors = "fan-stop-admission-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_ADMISSION_VECTORS";
    private const int ServicePid = 42;
    private static readonly long ServiceStart = DateTime.UnixEpoch.Ticks;
    private static readonly Guid Operation = new("6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10");
    private static readonly Guid ControllerSession = new("0b7e4c1a-93d5-4f60-8c21-5e9a7d3f1b42");

    private const string Comment =
        "Recorded by FanStopAdmissionNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_ADMISSION_VECTORS set to this directory. Contracts are "
        + "indices into FanStopModelContract.All. The constants row records the reviewed driver pin, enum "
        + "wire values and the managed message literals (read from the named source files where managed "
        + "builds them inline). A host row reads WindowsHostIdentitySource.ReadExactIdentity for its "
        + "contract's Host over a scripted platform (isWindows, isWorkstation, version, architecture; "
        + "default x64 Windows client 10.0.26100.0, or throw with an HResult) and a scripted registry "
        + "whose values default to the contract's exact identity with SKU RZ09-TEST and BIOSVersion 9.99; "
        + "values overrides key Source/Value to a string, null (missing), {int} (a non-string) or "
        + "{throw} (an IOException with that HResult). A currentHost row records the index "
        + "ForCurrentWindowsHost would choose over the same sources (its one-line body over injected "
        + "sources). An smbios row records ReadReportedEcVersion of its hex bytes; a hidPaths row "
        + "ParsePresentHidPaths of its buffer (null where it throws); a hidTarget row the contract's "
        + "IsTargetHidPath; a paths row Path.IsPathFullyQualified, Path.Combine with DriverRelativePath and "
        + "IsConfiguredDriverPath against expected (default C:\\Windows plus that path); a driver row "
        + "MatchesDriver over the admitted metadata with its overrides. A model row records "
        + "So6120ServiceModelAdmission.Assess for its contract over the journal CreateJournal makes "
        + "(optionally for another contract or service PID) and admitted metadata with host, ec and hid "
        + "overrides; an hid identity is [vendor, product, usage page, usage, feature length] with an "
        + "optional HID version number. A firmware row runs CaptureFirmwareForService for its family "
        + "with a scripted host (a contract's identity or a failure) and version (null, a version or "
        + "unavailable), then SelectFirmware, and records the selected index or the exception type and "
        + "whether the version was read, with its message unless it is the scripted IOException. A "
        + "diagnostics row records So6120ServiceInitialAdmissionDiagnostics.Refusal.";

    private static readonly string[] Sections =
        ["constants", "host", "currentHost", "smbios", "hidPaths", "hidTarget", "paths", "driver", "model", "firmware",
            "diagnostics"];

    [Fact]
    public void NativeFanStopAdmissionVectors_MatchManagedAdmission()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, Vectors)
            : Path.Combine(output, Vectors);
        JsonObject vectors = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. Sections], vectors.Select(member => member.Key).ToArray());
        if (!string.IsNullOrEmpty(output)) { vectors["comment"] = Comment; }
        Assert.Equal(Comment, (string)vectors["comment"]!);
        var failures = new List<string>();
        var names = new HashSet<string>();

        foreach (JsonObject row in Rows("constants")) { Record(row, "value", Constants()); }
        foreach (JsonObject row in Rows("host"))
        {
            FanStopModelContract contract = Contract(row["contract"]);
            Record(row, "result", Host(new ScriptedHost(row, contract), contract));
        }
        foreach (JsonObject row in Rows("currentHost"))
        {
            var host = new ScriptedHost(row, Contract(row["base"]));
            FanStopModelContract? selected = FanStopModelContract.All.FirstOrDefault(contract =>
                contract.MatchesHost(host.Read(contract)));
            Record(row, "selected", selected is null ? null : Index(selected));
        }
        foreach (JsonObject row in Rows("smbios"))
        {
            Version? version = So6120WindowsSupervisedMetadata.ReadReportedEcVersion(
                Convert.FromHexString((string)row["raw"]!));
            Record(row, "version", version is null ? null : new JsonArray(version.Major, version.Minor));
        }
        foreach (JsonObject row in Rows("hidPaths"))
        {
            JsonNode? paths;
            try
            {
                paths = new JsonArray([.. So6120WindowsSupervisedMetadata.ParsePresentHidPaths(
                    ((string)row["buffer"]!).AsSpan()).Select(item => JsonValue.Create(item))]);
            }
            catch (IOException) { paths = null; }
            Record(row, "paths", paths);
        }
        foreach (JsonObject row in Rows("hidTarget"))
        {
            Record(row, "target", Contract(row["contract"]).IsTargetHidPath((string)row["path"]!));
        }
        foreach (JsonObject row in Rows("paths"))
        {
            string value = (string)row["path"]!;
            string expected = (string?)row["expected"]
                ?? Path.Combine(@"C:\Windows", So6120SupervisedAdmission.DriverRelativePath);
            Record(row, "qualified", Path.IsPathFullyQualified(value));
            Record(row, "combined", Path.Combine(value, So6120SupervisedAdmission.DriverRelativePath));
            Record(row, "configured", So6120SupervisedAdmission.IsConfiguredDriverPath(value, expected));
        }
        foreach (JsonObject row in Rows("driver"))
        {
            Record(row, "matches", So6120SupervisedAdmission.MatchesDriver(Driver(row["metadata"]?.AsObject())));
        }
        foreach (JsonObject row in Rows("model"))
        {
            FanStopModelContract contract = Contract(row["contract"]);
            JsonObject journal = row["journal"]?.AsObject() ?? [];
            So6120JournalIdentity identity = Journal(Contract(journal["contract"] ?? row["contract"]),
                (int?)journal["servicePid"] ?? ServicePid);
            So6120AdmissionAssessment assessment = So6120ServiceModelAdmission.Assess(contract, identity,
                ServicePid, ServiceStart, Metadata(contract, row["metadata"]?.AsObject() ?? []));
            Record(row, "assessment", (int)assessment);
        }
        foreach (JsonObject row in Rows("firmware")) { Record(row, "result", Firmware(row)); }
        foreach (JsonObject row in Rows("diagnostics"))
        {
            Record(row, "refusal", So6120ServiceInitialAdmissionDiagnostics.Refusal(
                (string)row["stage"]!, (string)row["detail"]!));
        }

        if (!string.IsNullOrEmpty(output))
        {
            var text = new StringBuilder("{\n\"comment\":").Append(vectors["comment"]!.ToJsonString());
            foreach (string section in Sections)
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", vectors[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            text.Append("\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);

        IEnumerable<JsonObject> Rows(string section)
        {
            foreach (JsonNode? entry in vectors[section]!.AsArray())
            {
                JsonObject row = entry!.AsObject();
                Assert.True(names.Add((string)row["name"]!), (string?)row["name"]);
                yield return row;
            }
        }

        void Record(JsonObject row, string member, JsonNode? observed)
        {
            if (!string.IsNullOrEmpty(output)) { row[member] = observed; }
            else if (!JsonNode.DeepEquals(row[member], observed))
            {
                failures.Add($"{row["name"]} {member}: {observed?.ToJsonString() ?? "null"}");
            }
        }
    }

    private static FanStopModelContract Contract(JsonNode? index) => FanStopModelContract.All[(int)index!];

    private static int Index(FanStopModelContract contract) =>
        FanStopModelContract.All.ToList().IndexOf(contract);

    private static JsonNode Constants()
    {
        string root = FindRepositoryRoot();
        return new JsonObject
        {
            ["manufacturers"] = new JsonArray([.. FanStopModelContract.All.Select(item => JsonValue.Create(item.Host.Manufacturer))]),
            ["productNames"] = new JsonArray([.. FanStopModelContract.All.Select(item => JsonValue.Create(item.Host.ProductName))]),
            ["modelScoped"] = new JsonArray([.. FanStopModelContract.All.Select(item =>
                JsonValue.Create(item.Host.FirmwareAdmission == FirmwareAdmissionScope.ModelScoped))]),
            ["driverName"] = So6120SupervisedAdmission.DriverName,
            ["driverRelativePath"] = So6120SupervisedAdmission.DriverRelativePath,
            ["driverTarget"] = So6120SupervisedAdmission.DriverTarget,
            ["driverBytes"] = So6120SupervisedAdmission.DriverBytes,
            ["driverSha256"] = So6120SupervisedAdmission.DriverHash,
            ["kernelDriver"] = (int)ServiceType.KernelDriver,
            ["running"] = (int)ServiceControllerStatus.Running,
            ["serviceStatusNames"] = new JsonArray([.. Enum.GetValues<ServiceControllerStatus>()
                .Select(status => new JsonArray((int)status, status.ToString()))]),
            ["assessments"] = new JsonArray([.. Enum.GetValues<So6120AdmissionAssessment>()
                .Select(value => new JsonArray((int)value, value.ToString()))]),
            ["stages"] = new JsonArray([.. Enum.GetValues<So6120MetadataStage>()
                .Select(value => new JsonArray((int)value, value.ToString()))]),
            ["failureReasons"] = new JsonArray([.. Enum.GetValues<HostIdentityFailureReason>()
                .Select(value => new JsonArray((int)value, value.ToString()))]),
            ["platformNotSupported"] = new PlatformNotSupportedException().Message,
            ["pinMessages"] = Literals(root, @"src\OpenBlade.FanStop.Core\So6120NativeAcquisition.cs",
                @"new InvalidOperationException\(""([^""]+)""\)"),
            ["smbiosUnavailable"] = Literals(root, @"src\OpenBlade.FanStop.Core\So6120WindowsSupervisedMetadata.cs",
                @"new IOException\(\$""(The OS SMBIOS table[^""]+)""\)"),
            ["firmwareMessages"] = Literals(root, @"src\OpenBlade.FanStop.Guardian\So6120ServiceAdmissionPolicies.cs",
                @"new InvalidDataException\(""([^""]+)""\)"),
            ["hostNotReviewed"] = Literals(root, @"src\OpenBlade.FanStop.Guardian\Program.cs",
                @"new InvalidDataException\(""(No reviewed Fan Stop contract[^""]+)""\)"),
            ["ownerMessages"] = Literals(root, @"src\OpenBlade.FanStop.Guardian\So6120ServiceDutyPlatform.cs",
                @"new InvalidOperationException\(\$?""((?:Fresh|Service owner)[^""]+)""\)"),
        };
    }

    private static JsonArray Literals(string root, string file, string pattern) =>
        new([.. Regex.Matches(File.ReadAllText(Path.Combine(root, file)), pattern)
            .Select(match => JsonValue.Create(match.Groups[1].Value))]);

    private static JsonNode Host(ScriptedHost host, FanStopModelContract contract)
    {
        HostIdentityReadResult read = host.Read(contract);
        if (read.Evidence is { } evidence && read.Failure is null)
        {
            return new JsonObject
            {
                ["evidence"] = new JsonObject
                {
                    ["manufacturer"] = evidence.Manufacturer,
                    ["productName"] = evidence.ProductName,
                    ["sku"] = evidence.Sku,
                    ["biosVersion"] = evidence.BiosVersion,
                },
            };
        }
        HostIdentityFailureDetail detail = read.HostIdentityFailure!;
        return new JsonObject
        {
            ["failure"] = new JsonObject
            {
                ["reason"] = (int)detail.Reason,
                ["source"] = detail.Source,
                ["field"] = detail.Field,
                ["expected"] = detail.ExpectedValue,
                ["actual"] = detail.ActualValue,
                ["hresult"] = detail.HResult,
            },
        };
    }

    private sealed class ScriptedHost(JsonObject row, FanStopModelContract identity)
        : IRegistryValueSource, IWindowsPlatformEvidenceSource
    {
        internal HostIdentityReadResult Read(FanStopModelContract contract) =>
            new WindowsHostIdentitySource(this, this, contract.Host).ReadExactIdentity();

        public WindowsPlatformEvidence Read()
        {
            JsonObject platform = row["platform"]?.AsObject() ?? [];
            if (platform["throw"] is { } hresult) { throw new IOException("scripted platform", (int)hresult); }
            int[] version = platform["version"]?.AsArray().Select(item => (int)item!).ToArray() ?? [10, 0, 26100, 0];
            return new((bool?)platform["isWindows"] ?? true, (bool?)platform["isWorkstation"] ?? true,
                new Version(version[0], version[1], version[2], version[3]),
                Enum.Parse<Architecture>((string?)platform["architecture"] ?? "X64"));
        }

        public object? Read(RegistryHive hive, RegistryView view, string key, string valueName)
        {
            Assert.Equal(RegistryHive.LocalMachine, hive);
            Assert.Equal(RegistryView.Registry64, view);
            string source = key switch
            {
                @"HARDWARE\DESCRIPTION\System\BIOS" => "BIOS",
                @"SYSTEM\CurrentControlSet\Control\SystemInformation" => "SystemInformation",
                _ => throw new InvalidOperationException(key),
            };
            string name = $"{source}/{valueName}";
            JsonObject values = row["values"]?.AsObject() ?? [];
            if (!values.TryGetPropertyValue(name, out JsonNode? value))
            {
                return valueName switch
                {
                    "SystemManufacturer" => identity.Host.Manufacturer,
                    "SystemProductName" => identity.Host.ProductName,
                    "SystemSKU" => "RZ09-TEST",
                    "BIOSVersion" => "9.99",
                    _ => throw new InvalidOperationException(valueName),
                };
            }
            return value switch
            {
                null => null,
                JsonObject { } scripted when scripted["throw"] is { } hresult =>
                    throw new IOException("scripted registry", (int)hresult),
                JsonObject { } scripted => (int)scripted["int"]!,
                _ => (string)value!,
            };
        }
    }

    private static So6120DriverMetadata Driver(JsonObject? overrides)
    {
        JsonObject values = overrides ?? [];
        string? Text(string name, string? fallback) =>
            values.TryGetPropertyValue(name, out JsonNode? value) ? (string?)value : fallback;
        long? Bytes() => values.TryGetPropertyValue("bytes", out JsonNode? value) ? (long?)value : 15008;
        return new(Text("windowsDirectory", @"C:\Windows")!,
            Text("configuredPath", @"\SystemRoot\System32\Drivers\inpoutx64.sys")!,
            Text("filePath", @"C:\Windows\System32\Drivers\inpoutx64.sys"),
            (ServiceType)((int?)values["serviceType"] ?? (int)ServiceType.KernelDriver),
            (ServiceControllerStatus)((int?)values["serviceStatus"] ?? (int)ServiceControllerStatus.Running),
            Bytes(), Text("sha256", So6120SupervisedAdmission.DriverHash), Text("dosTarget", @"\Device\inpoutx64"));
    }

    private static So6120JournalIdentity Journal(FanStopModelContract contract, int servicePid)
    {
        So6120JournalIdentity identity = So6120ServiceModelAdmission.CreateJournal(contract, Operation, servicePid,
            ServiceStart);
        return identity with { Owner = identity.Owner with { ControllerSession = ControllerSession } };
    }

    private static string PathFor(FanStopModelContract contract) =>
        $@"\\?\hid#vid_{contract.VendorId:x4}&pid_{contract.ProductId:x4}&mi_03&col01#fixture";

    private static So6120SupervisedMetadata Metadata(FanStopModelContract contract, JsonObject overrides)
    {
        HostIdentityReadResult host = overrides["hostContract"] is { } other
            ? new(new HostIdentityEvidence(Contract(other).Host.Manufacturer, Contract(other).Host.ProductName,
                "variant", "9.99"), null)
            : overrides["hostFailure"] is not null
                ? new(null, HidSessionFailureKind.IdentityBlocked)
                : new(new HostIdentityEvidence(contract.Host.Manufacturer, contract.Host.ProductName, "variant", "9.99"),
                    null);
        Version? ec = overrides.TryGetPropertyValue("ec", out JsonNode? version)
            ? version is null ? null : new Version((int)version[0]!, (int)version[1]!)
            : contract.EcVersion;
        IReadOnlyList<So6120HidMetadata> hid = overrides["hid"] is JsonArray candidates
            ? [.. candidates.Select(item => Candidate(contract, item!.AsObject()))]
            : [new(PathFor(contract), new(contract.VendorId, contract.ProductId, 1, 2, 91))];
        return new(new(Operation, 1, TimeProvider.System, 0), 0, Architecture.X64, host, ec, hid,
            new(false, 0, 1, 1), Driver(null), [], ServiceControllerStatus.Running, [ServicePid]);
    }

    private static So6120HidMetadata Candidate(FanStopModelContract contract, JsonObject candidate)
    {
        HidHandleIdentity? identity = candidate["identity"] is JsonArray values
            ? new((ushort)(int)values[0]!, (ushort)(int)values[1]!, (ushort)(int)values[2]!, (ushort)(int)values[3]!,
                (ushort)(int)values[4]!, values.Count > 5 ? (ushort)(int)values[5]! : (ushort)0)
            : null;
        return new((string?)candidate["path"] ?? PathFor(contract), identity, (int?)candidate["openError"]);
    }

    private static JsonNode Firmware(JsonObject row)
    {
        FanStopModelContract family = Contract(row["family"]);
        var host = row["host"] is JsonValue value && value.TryGetValue(out int index)
            ? new HostIdentityReadResult(new HostIdentityEvidence(Contract(index).Host.Manufacturer,
                Contract(index).Host.ProductName, null, null), null)
            : new HostIdentityReadResult(null, HidSessionFailureKind.IdentityBlocked);
        bool versionRead = false;
        Version? ReadVersion()
        {
            versionRead = true;
            return row["ec"] switch
            {
                null => null,
                JsonArray pair => new Version((int)pair[0]!, (int)pair[1]!),
                _ => throw new IOException("scripted SMBIOS"),
            };
        }
        try
        {
            So6120ServiceFirmwareMetadata metadata = So6120WindowsSupervisedMetadata.CaptureFirmwareForService(family,
                () => host, ReadVersion, (bool?)row["x64"] ?? true ? Architecture.X64 : Architecture.Arm64);
            FanStopModelContract selected = So6120ServiceModelAdmission.SelectFirmware(family, metadata);
            return new JsonObject { ["selected"] = Index(selected), ["versionRead"] = versionRead };
        }
        catch (Exception error)
        {
            return new JsonObject
            {
                ["exception"] = error.GetType().Name,
                ["message"] = error is IOException ? null : error.Message,
                ["versionRead"] = versionRead,
            };
        }
    }

    private static string FindRepositoryRoot()
    {
        DirectoryInfo? directory = new(AppContext.BaseDirectory);
        while (directory is not null)
        {
            if (File.Exists(Path.Combine(directory.FullName, "OpenBlade.slnx"))) { return directory.FullName; }
            directory = directory.Parent;
        }

        throw new DirectoryNotFoundException("Could not locate the OpenBlade repository root.");
    }
}
