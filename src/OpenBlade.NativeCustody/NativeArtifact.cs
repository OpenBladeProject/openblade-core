using System.Buffers.Binary;
using System.Collections.Immutable;
using System.Reflection.PortableExecutable;
using System.Security.Cryptography;
using System.Text;

namespace OpenBlade.NativeCustody;

// Package facts only. Neither the compiled marker nor this inventory proves loaded origin.
internal sealed record NativeArtifact(string Id, string Role, string Target, string Source,
    string Features, string Compiler, string Profile, long Size, string Sha256, string Imports,
    int Schema = 1, string Capabilities = "none")
{
    // Largest compiled build identity (.obid section), in bytes. build.rs and
    // the Rust readers share MAX_IDENTITY_BYTES from
    // native_package/identity_bound.rs, and a Rust test pins this value. The
    // sorted Cargo feature list is most of the record and grows with every
    // Agent capability; the worst shippable composition was 977 bytes when
    // this bound was raised from 1024.
    internal const int MaximumIdentityBytes = 4096;
    // Largest base64 artifact record a package carries. An identity at
    // MaximumIdentityBytes plus its size, digest and imports fits. The
    // package's 16384-byte record bound limits all of them. Rust states the same
    // MAX_ARTIFACT_RECORD_BASE64.
    internal const int MaximumRecordBase64 = 10924;
    // The record bytes that base64 holds (8193). Encode refuses a longer record
    // instead of producing one the package must refuse; only a hand-built
    // artifact can reach it, since an identity at the bound with 2048-character
    // imports is about 6.2 KB.
    internal const int MaximumRecordBytes = MaximumRecordBase64 / 4 * 3;
    // Largest role image Inspect admits. The package role inventory
    // (WindowsNativeRoleInventory.MaximumRoleImageBytes) states the same bound,
    // and a test pins the two together.
    internal const int MaximumImageBytes = 64 * 1024 * 1024;

    internal bool HasStartupCustody => Features.Split(',').Contains("startup-custody-v1", StringComparer.Ordinal);
    internal bool PrivateCustody => Schema == 2 && Capabilities.Split(',').Contains("private-service-custody-v1", StringComparer.Ordinal);
    internal bool MetadataOnly => Schema == 2 && Capabilities.Split(',').Contains("service-metadata-only-v1", StringComparer.Ordinal);
    internal bool ReadOnlyMailbox => !ThermalMutation && Schema == 2 && Capabilities.Split(',').Contains("service-mailbox-observation-v1", StringComparer.Ordinal);
    internal bool TemporaryChargeMutation => Schema == 2 && Capabilities.Split(',').Contains("service-temporary-charge-v1", StringComparer.Ordinal);
    internal bool BatteryMutation => Schema == 2 && Capabilities.Split(',').Contains("service-battery-policy-v1", StringComparer.Ordinal);
    internal bool FanMutation => Schema == 2 && Capabilities.Split(',').Contains("service-fan-mutation-v2", StringComparer.Ordinal);
    internal bool ThermalMutation => Schema == 2 && Capabilities.Split(',').Contains("service-thermal-mutation-v1", StringComparer.Ordinal);
    // build.rs appends this marker to a Service built with the HyperBoost exit, the only producer of rows 80-83.
    internal bool HyperBoostExitMutation => Schema == 2 && Capabilities.Split(',').Contains("service-thermal-hyperboost-exit-v1", StringComparer.Ordinal);
    // build.rs appends this marker to a Service built with owned HyperBoost, the only producer of destination-100 rows.
    internal bool HyperBoostMutation => Schema == 2 && Capabilities.Split(',').Contains("service-hyperboost-v1", StringComparer.Ordinal);
    internal bool RequiresMailboxHandoff => ReadOnlyMailbox || ThermalMutation;
    internal string StartupPolicy => TemporaryChargeMutation ? "service-temporary-charge-v1" : BatteryMutation ? "service-battery-policy-v1" : FanMutation ? "service-fan-mutation-v2" : ThermalMutation ? "service-thermal-mutation-v1" : MetadataOnly ? "service-metadata-only-v1" : ReadOnlyMailbox ? "service-mailbox-observation-v1" : Schema == 1 ? "metadata-only-no-firmware" : "service-hardware-compile-check";

    internal static string[] StartupPolicies { get; } = ["metadata-only-no-firmware", "service-hardware-compile-check", "service-metadata-only-v1", "service-mailbox-observation-v1",
        "service-thermal-mutation-v1", "service-fan-mutation-v2", "service-battery-policy-v1", "service-temporary-charge-v1"];

    internal byte[] Encode()
    {
        string[] fields = [Id, Role, Target, Source, Features, Compiler, Profile,
            Size.ToString(System.Globalization.CultureInfo.InvariantCulture), Sha256, Imports];
        byte[] record = NativeCanonical.Lines($"OpenBlade.NativeArtifactRecord.v{Schema}", Schema == 1 ? fields : [.. fields, Capabilities]);
        if (record.Length > MaximumRecordBytes) { throw new InvalidDataException("Native artifact record exceeds the package bound."); }
        return record;
    }

    internal static string[] RecordFields(byte[] bytes)
    {
        bool v2 = bytes.AsSpan().StartsWith("OpenBlade.NativeArtifactRecord.v2\n"u8);
        return NativeCanonical.ParseLines(bytes, v2 ? "OpenBlade.NativeArtifactRecord.v2" : "OpenBlade.NativeArtifactRecord.v1", v2 ? 12 : 11);
    }

    // Whether this build admits what the artifact record names, by the check that
    // Inspect makes on the image itself.
    internal static bool AdmitsBuild(string[] record)
    {
        bool v2 = record.Length == 11;
        try { RequireCapabilities(v2 ? 2 : 1, record[1], record[4].Split(',', StringSplitOptions.RemoveEmptyEntries), v2 ? record[10] : "none"); return true; }
        catch (InvalidDataException) { return false; }
    }

    // The one build the guardian role has: Cargo's feature closure of
    // service-fan-stop-guardian-host-v1, and the capability build.rs records
    // for it. The Service and Session Agent refuse the guardian's features
    // below, so its image fits neither of their slots.
    internal const string GuardianFeatures = "driver-api-trust,service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1";
    internal const string GuardianCapabilities = "service-fan-stop-guardian-host-v1";

    // Capabilities describe role composition. Features retain the whole Cargo
    // invocation, including Service features shared by a combined Agent build.
    private static void RequireCapabilities(int schema, string role, string[] features, string capabilities)
    {
        if (role == NativePackageRecipe.GuardianRole)
        {
            if (schema != 2 || string.Join(',', features) != GuardianFeatures || capabilities != GuardianCapabilities)
            { throw new InvalidDataException("The Fan Stop guardian role takes its exact host build only."); }
            return;
        }
        bool metadata = features.Contains("service-metadata-only-v1", StringComparer.Ordinal);
        bool hardware = features.Contains("service-hardware-compile-check", StringComparer.Ordinal);
        bool firmware = features.Contains("firmware-performance-compile-check", StringComparer.Ordinal);
        bool observation = features.Contains("service-mailbox-observation-v1", StringComparer.Ordinal);
        bool mutation = features.Contains("service-thermal-mutation-v1", StringComparer.Ordinal);
        bool fan = features.Contains("service-fan-mutation-v2", StringComparer.Ordinal);
        bool battery = features.Contains("service-battery-policy-v1", StringComparer.Ordinal);
        bool temporary = features.Contains("service-temporary-charge-v1", StringComparer.Ordinal);
        bool agentBattery = features.Contains("agent-battery-report-v1", StringComparer.Ordinal);
        bool agentDisplay = features.Contains("agent-display-query-v1", StringComparer.Ordinal);
        bool agentWrite = features.Contains("agent-display-brightness-write-v1", StringComparer.Ordinal);
        bool agentHdr = features.Contains("agent-display-hdr-write-v1", StringComparer.Ordinal);
        bool agentRefresh = features.Contains("agent-display-refresh-write-v1", StringComparer.Ordinal);
        bool agentColor = features.Contains("agent-display-color-write-v1", StringComparer.Ordinal);
        bool agentProfile = features.Contains("agent-display-profile-apply-v1", StringComparer.Ordinal);
        bool agentGpu = features.Contains("agent-gpu-v1", StringComparer.Ordinal);
        // Keyboard Driver-mode ownership writes 00/04, which no admitted composition sends, and its
        // low-power release and D1 fan handback are a later slice. Refuse its feature and its capability
        // marker by name, before the read and trigger features built with it, until a packaging stage
        // admits it (docs/windows-rust-development-service.md). Setup's install gate over the
        // Driver-mode record is ready for that stage (NativeOwnerCustody.RequireInheritable).
        if (features.Contains("service-keyboard-driver-mode-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-keyboard-driver-mode-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Keyboard Driver-mode ownership is not admitted for packaging."); }
        // GPU clock tuning writes NVIDIA driver state through NVML, the display driver package's implementation
        // admitted by the native Service's driver-trust gate (nvml_library). Refuse its feature and its capability
        // marker by name, before the triggers it extends, until a packaging stage admits it.
        if (features.Contains("service-gpu-clock-tuning-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-gpu-clock-tuning-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("GPU clock tuning is not admitted for packaging."); }
        // Maintain-desired-state convergence writes without a request. Refuse its feature and its
        // capability marker by name, before the triggers it extends, until a packaging stage admits it.
        if (features.Contains("service-thermal-convergence-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-thermal-convergence-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Thermal convergence is not admitted for packaging."); }
        // Automatic reconciliation of saved intent is not admitted for packaging. Refuse its
        // feature and its capability marker by name, whatever else the record claims.
        if (features.Contains("service-profile-triggers-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-profile-triggers-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Automatic profile reconciliation is not admitted for packaging."); }
        // The Fan Stop guardian owner holds InpOut and the duty session in its own process; the native
        // library refuses to build it beside either entry. Refuse the features of the owner and of its
        // process, and their capability markers, by name too, so no record can carry them into a package.
        if (((string[])["service-fan-stop-guardian-v1", GuardianCapabilities]).Any(name =>
            features.Contains(name, StringComparer.Ordinal) || capabilities.Split(',').Contains(name, StringComparer.Ordinal)))
        { throw new InvalidDataException("The Fan Stop guardian is not admitted for packaging."); }
        // The periodic adapter classification reconciles saved intent when it finds another adapter. No
        // packaging stage has admitted it. Refuse its feature and its capability marker by name.
        if (features.Contains("service-power-observation-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-power-observation-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The periodic adapter classification is not admitted for packaging."); }
        // The Service's guardian client launches the guardian process and delegates the control
        // hardware to it for an owned Stop. No packaging stage has admitted it. Refuse its feature
        // and its capability marker by name, before the Fan Stop it extends.
        if (features.Contains("service-fan-stop-guardian-client-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-fan-stop-guardian-client-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The Fan Stop guardian client is not admitted for packaging."); }
        // The firmware compatibility override saves the user's configuration aggregate, which no packaging stage
        // has admitted a native Service to write. Refuse its feature and its capability marker by name, before the
        // Fan Stop and profile store it extends.
        if (features.Contains("service-firmware-override-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-firmware-override-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The firmware compatibility override is not admitted for packaging."); }
        // Fan Stop is served with its guardian unavailable: it stores settings and refuses Stop.
        // No packaging stage has admitted it. Refuse its feature and its capability marker by name,
        // before the profiles it extends (docs/windows-rust-development-service.md).
        if (features.Contains("service-fan-stop-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-fan-stop-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Fan Stop is not admitted for packaging."); }
        // No packaging stage has admitted a Service that serves updateProfiles. Refuse the
        // feature and the capability by name, whatever else the record claims.
        if (features.Contains("service-profiles-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-profiles-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Profile serving is not admitted for packaging."); }
        // The read-only keyboard Driver mode sends a command no admitted composition sends. The
        // transaction pool its queries draw on is now reclaimed (docs/windows-rust-development-service.md);
        // admitting the feature is a separate packaging decision. Until then, refuse its feature and
        // its capability marker by name.
        if (features.Contains("service-keyboard-driver-mode-read-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-keyboard-driver-mode-read-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The keyboard Driver-mode read is not admitted for packaging."); }
        // The live-reading read sends the 0D/88 fan speed queries no admitted composition sends. Refuse
        // its feature and its capability marker by name until a packaging stage admits it
        // (docs/windows-rust-development-service.md).
        if (features.Contains("service-live-readings-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-live-readings-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The live-reading read is not admitted for packaging."); }
        // The diagnostic export answers with an archive of the caller-projected status. No admitted
        // composition serves it, and admitting it is a separate packaging decision. Refuse its feature
        // and its capability marker by name (docs/windows-rust-development-service.md).
        if (features.Contains("service-diagnostics-export-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-diagnostics-export-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The diagnostic export is not admitted for packaging."); }
        // The performance shortcut writes a thermal preset no packaged request names, and its preview
        // publishes status without the operation gate. Admitting them is a separate packaging decision.
        // Refuse the feature and its capability marker by name (docs/windows-rust-development-service.md).
        if (features.Contains("service-performance-shortcut-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-performance-shortcut-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The performance shortcut is not admitted for packaging."); }
        // The HyperBoost exit to a battery preset writes managed's restore pair in HyperBoost, which has
        // no capture evidence on battery. Admitting it is a separate packaging decision. Refuse the
        // feature and its capability marker by name (docs/windows-rust-development-service.md).
        if (features.Contains("service-thermal-hyperboost-exit-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-thermal-hyperboost-exit-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The HyperBoost exit is not admitted for packaging."); }
        // Owned HyperBoost writes the enable pair. Its handback item (NativeHandbackStanding) exists, but no
        // packaged pairing has been reviewed with it. Admitting it is a separate packaging decision. Refuse the
        // feature and its capability marker by name (docs/windows-rust-development-service.md).
        if (features.Contains("service-hyperboost-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-hyperboost-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Owned HyperBoost is not admitted for packaging."); }
        // The manual fan curve loop writes per-channel fan targets from host temperature samples every second,
        // under the v4 fan journal record no packaged reader has been reviewed with. Admitting it is a separate
        // packaging decision. Refuse the feature and its capability marker by name (docs/windows-rust-native-fans.md).
        if (features.Contains("service-fan-curve-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-fan-curve-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The manual fan curve is not admitted for packaging."); }
        // The cooling pad writes a second USB device, the RC21-0230, and keeps its restoration state in its own
        // machine directory, which no packaged handback has been reviewed with. Admitting it is a separate
        // packaging decision. Refuse the feature and its capability marker by name (docs/windows-native-cooling-pad.md).
        if (features.Contains("service-cooling-pad-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-cooling-pad-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The cooling pad is not admitted for packaging."); }
        // Keyboard lighting writes the 03/03, 03/00 and 03/02 setters, which no admitted composition sends,
        // and its attended RZ09-0581 validation is outstanding. Admitting it is a separate packaging decision.
        // Refuse the feature and its capability marker by name (docs/windows-native-lighting.md).
        if (features.Contains("service-lighting-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-lighting-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Keyboard lighting is not admitted for packaging."); }
        // The keyboard lighting policy saves the lighting control mode and serves the lighting refusal ladders over
        // the lighting composition, which packaging has not admitted. Admitting it is a separate packaging decision.
        // Refuse the feature and its capability marker by name (docs/windows-native-lighting.md).
        if (features.Contains("service-lighting-policy-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-lighting-policy-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Keyboard lighting policy is not admitted for packaging."); }
        // The host-rendered keyboard effects draw Reactive, Ripple, the session frames and imported sequences through the
        // lighting composition, which packaging has not admitted, and their attended RZ09-0581 validation is outstanding.
        // Admitting them is a separate packaging decision. Refuse the feature and its capability marker by name
        // (docs/windows-native-lighting.md).
        if (features.Contains("service-lighting-effects-v2", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-lighting-effects-v2", StringComparer.Ordinal))
        { throw new InvalidDataException("Host-rendered keyboard lighting effects are not admitted for packaging."); }
        // The host lighting input feeds key pulses, ambient and audio-meter frames and the playback mute overlay into those
        // effects through persistent stream connections, which packaging has not admitted, and its attended RZ09-0581
        // validation is outstanding. Refuse the feature and its capability marker by name (docs/windows-native-lighting.md).
        if (features.Contains("service-lighting-input-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-lighting-input-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Host lighting input is not admitted for packaging."); }
        // The lighting ownership and restore writes lighting automatically from the origin tick, beside a competing
        // controller when the user's override policy is on and while the console session is locked, which packaging has
        // not admitted, and its attended RZ09-0581 validation is outstanding. Refuse the feature and its capability
        // marker by name (docs/windows-native-lighting.md).
        if (features.Contains("service-lighting-restore-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-lighting-restore-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Keyboard lighting ownership and restore is not admitted for packaging."); }
        // The Windows Dynamic Lighting advisory publishes what the unadmitted Agent role reports, over the lighting
        // policy composition, which packaging has not admitted either. Refuse the feature and its capability marker by
        // name (docs/windows-native-lighting.md).
        if (features.Contains("service-dynamic-lighting-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-dynamic-lighting-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The Windows Dynamic Lighting advisory is not admitted for packaging."); }
        // The special-key binding capability publishes managed's ReadWrite access and slot set with the lighting
        // composition, which packaging has not admitted, and the Agent role that reads it is refused too. Refuse the
        // feature and its capability marker by name (docs/windows-native-service-special-keys.md).
        if (features.Contains("service-special-key-bindings-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-special-key-bindings-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The special-key binding capability is not admitted for packaging."); }
        // The one-shot laptop controls write the 0F/18, 02/06, 00/08 and 18/04 setters, which no admitted
        // composition sends, and their attended RZ09-0581 validation is outstanding. A handback carries their
        // pending entries (NativeHandbackStanding), and Setup installs a later build over their record once it is
        // settled (NativeOwnerCustody.RequireInheritable). Admitting them is a separate packaging decision. Refuse
        // the feature and its capability marker by name
        // (docs/windows-rust-development-service.md).
        if (features.Contains("service-one-shot-laptop-controls-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-one-shot-laptop-controls-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("One-shot laptop controls are not admitted for packaging."); }
        // Display-brightness input submits RzCommon input IOCTLs that have no readback and no capture
        // evidence. Admitting it is a separate packaging decision. Refuse the feature and its capability
        // marker by name (docs/windows-rust-development-service.md).
        if (features.Contains("service-brightness-hid-usage-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-brightness-hid-usage-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("Native display-brightness input is not admitted for packaging."); }
        // The Tray's shutdown stops the Service, and the Session Agent's power relay answers suspend and
        // resume reports. Neither has an attended validation. Admitting them is a separate packaging
        // decision. Refuse each feature and its capability marker by name (docs/windows-rust-development-service.md).
        if (features.Contains("service-lifecycle-shutdown-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-lifecycle-shutdown-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The native shutdown operation is not admitted for packaging."); }
        if (features.Contains("service-session-power-relay-v1", StringComparer.Ordinal) || capabilities.Split(',').Contains("service-session-power-relay-v1", StringComparer.Ordinal))
        { throw new InvalidDataException("The native session power relay is not admitted for packaging."); }
        // The application-context reporter is not admitted for packaging either. Refuse its
        // feature and its capability marker by name until a packaging stage admits both.
        // That stage must also pair the reporter with a Service built with service-thermal-mutation-v1,
        // which alone serves reportApplicationContext (docs/windows-native-agent-application-reporter.md).
        if (features.Contains("agent-application-reporter-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-application-reporter-v1" or "session-application-reporter-v1"))
        { throw new InvalidDataException("The application reporter is not admitted for packaging."); }
        // The function-row hook is not admitted for packaging. Refuse its feature and its
        // capability marker by name until a stage admits the role (docs/windows-native-agent-function-row.md).
        if (features.Contains("agent-function-row-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-function-row-v1" or "session-function-row-v1"))
        { throw new InvalidDataException("The function-row hook is not admitted for packaging."); }
        // Display automation writes without a request. Refuse its feature and its capability marker by
        // name until a stage admits it (docs/windows-native-agent-display-automation.md).
        if (features.Contains("agent-display-automation-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-display-automation-v1" or "session-display-automation-v1"))
        { throw new InvalidDataException("Display automation is not admitted for packaging."); }
        // Power-mode automation changes the user's Windows power mode without a request. Refuse its
        // feature and its capability marker by name until a stage admits it
        // (docs/windows-native-agent-power-mode-automation.md).
        if (features.Contains("agent-power-mode-automation-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-power-mode-automation-v1" or "session-power-mode-automation-v1"))
        { throw new InvalidDataException("Power-mode automation is not admitted for packaging."); }
        // The session power relay reports to a Service operation no native Service serves yet. Refuse its
        // feature and its capability marker by name until a stage pairs both
        // (docs/windows-native-agent-session-power-relay.md).
        if (features.Contains("agent-session-power-relay-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-session-power-relay-v1" or "session-power-relay-v1"))
        { throw new InvalidDataException("The session power relay is not admitted for packaging."); }
        // Lighting suppression sends the user's idle and display edges to the Service. No stage selects it yet, so
        // its feature and its capability marker are refused by name (docs/windows-native-agent-lighting-policy.md).
        if (features.Contains("agent-lighting-policy-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-lighting-policy-v1" or "session-lighting-policy-v1"))
        { throw new InvalidDataException("Lighting suppression is not admitted for packaging."); }
        // Lighting input sends the playback mute state and the ambient and audio meter frames to the Service. No
        // stage selects it yet, so its feature and its capability marker are refused by name
        // (docs/windows-native-agent-lighting-input.md).
        if (features.Contains("agent-lighting-input-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-lighting-input-v1" or "session-lighting-input-v1"))
        { throw new InvalidDataException("Lighting input is not admitted for packaging."); }
        // Key-triggered lighting observes the internal keyboard's key presses and sends them to the Service as
        // reactive key pulses. No stage selects it yet, so its feature and its capability marker are refused by
        // name (docs/windows-native-agent-lighting-reactive.md).
        if (features.Contains("agent-lighting-reactive-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-lighting-reactive-v1" or "session-lighting-reactive-v1"))
        { throw new InvalidDataException("Key-triggered lighting is not admitted for packaging."); }
        // The microphone mute indicator sends the capture endpoints' mute state to the Service as a one-shot laptop
        // control. No stage selects it yet, so its feature and its capability marker are refused by name
        // (docs/windows-native-agent-microphone-mute.md).
        if (features.Contains("agent-microphone-mute-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-microphone-mute-v1" or "session-microphone-mute-v1"))
        { throw new InvalidDataException("The microphone mute indicator is not admitted for packaging."); }
        // The Dynamic Lighting observation sends the user's Windows switch and the laptop's LampArray presence to the
        // Service as an advisory. No stage selects it yet, so its feature and its capability marker are refused by name
        // (docs/windows-native-agent-dynamic-lighting.md).
        if (features.Contains("agent-dynamic-lighting-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-dynamic-lighting-v1" or "session-dynamic-lighting-v1"))
        { throw new InvalidDataException("The Dynamic Lighting observation is not admitted for packaging."); }
        // The special keys read the per-user binding file and run a bound key's action as typed Service requests.
        // Their input stage is unfinished and the native Service admits no key, so no stage selects them: the
        // feature and its capability marker are refused by name (docs/windows-native-agent-special-keys.md).
        if (features.Contains("agent-special-keys-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-special-keys-v1" or "session-special-keys-v1"))
        { throw new InvalidDataException("The special keys are not admitted for packaging."); }
        // The performance shortcuts stage a performance override for a key press as typed Service requests. No stage
        // selects them yet, so the feature and its capability marker are refused by name
        // (docs/windows-native-agent-performance-shortcut.md).
        if (features.Contains("agent-performance-shortcut-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-performance-shortcut-v1" or "session-performance-shortcut-v1"))
        { throw new InvalidDataException("The performance shortcuts are not admitted for packaging."); }
        // SnapTap on the Windows-hook backend runs its own A/D low-level hook on the exact SnapTap profiles. Its
        // Razer-driver backend is unfinished, so no stage selects it: the feature and its capability marker are
        // refused by name (docs/windows-native-agent-snap-tap.md).
        if (features.Contains("agent-snap-tap-windows-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-snap-tap-windows-v1" or "session-snap-tap-windows-v1"))
        { throw new InvalidDataException("SnapTap is not admitted for packaging."); }
        // SnapTap's Razer-driver backend runs a helper and a worker process of the Agent image that subscribe the
        // installed keyboard driver. It is unfinished, so the feature and its capability marker are refused by name
        // (docs/windows-native-agent-snap-tap.md).
        if (features.Contains("agent-snap-tap-driver-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-snap-tap-driver-v1" or "session-snap-tap-driver-v1"))
        { throw new InvalidDataException("SnapTap's Razer-driver backend is not admitted for packaging."); }
        // The THX audio endpoint loads a vendor client in a helper process of the Agent image. Its stages are unfinished,
        // so the feature and its capability marker are refused by name (docs/windows-native-agent-thx-audio.md).
        if (features.Contains("agent-thx-audio-v1", StringComparer.Ordinal) || capabilities.Split(',').Any(capability => capability is "agent-thx-audio-v1" or "session-thx-audio-v1"))
        { throw new InvalidDataException("The THX audio endpoint is not admitted for packaging."); }
        if (agentWrite && !agentDisplay) { throw new InvalidDataException("Brightness write requires the display query contract."); }
        if (agentHdr && !agentDisplay) { throw new InvalidDataException("HDR write requires the display query contract."); }
        if (agentRefresh && !agentDisplay) { throw new InvalidDataException("Refresh-rate write requires the display query contract."); }
        if (agentColor && !agentDisplay) { throw new InvalidDataException("Color-profile write requires the display query contract."); }
        if (agentProfile && !(agentWrite && agentHdr && agentRefresh && agentColor)) { throw new InvalidDataException("Display profile apply requires every display write it composes."); }
        if ((agentBattery || agentDisplay || agentWrite || agentHdr || agentRefresh || agentColor || agentProfile || agentGpu) && !features.Contains("native-agent-entry-compile-check", StringComparer.Ordinal)) { throw new InvalidDataException("Selected Agent queries require the native Agent entry."); }
        if (temporary && !battery) { throw new InvalidDataException("Temporary charge requires shared battery custody."); }
        if (battery && !fan) { throw new InvalidDataException("Battery mutation requires shared fan custody."); }
        if (fan && !mutation) { throw new InvalidDataException("Fan mutation requires the thermal custody contract."); }
        if (mutation && (!observation || !features.Contains("controller-admission-compile-check", StringComparer.Ordinal))) { throw new InvalidDataException("Thermal mutation requires mailbox custody and fresh controller admission."); }
        if (observation && (!hardware || metadata)) { throw new InvalidDataException("Mailbox observation requires its exclusive acquisition composition."); }
        if (schema == 1)
        {
            if (metadata || hardware || agentBattery || agentDisplay || agentWrite || agentHdr || agentRefresh || agentColor || agentProfile || agentGpu) { throw new InvalidDataException("Legacy artifacts cannot assert v2 composition."); }
            return;
        }
        string expected = "none";
        if (metadata && (hardware || firmware || features.Contains("hid-identity-compile-check", StringComparer.Ordinal) || features.Any(f => f.Contains("fixture", StringComparison.Ordinal) || f.StartsWith("scratch-", StringComparison.Ordinal))))
        { throw new InvalidDataException("Metadata composition includes incompatible acquisition or fixture features."); }
        if (hardware != firmware || (metadata || hardware) && !features.Contains("installed-service-candidate", StringComparer.Ordinal))
        { throw new InvalidDataException("Native feature composition contradicts its role provenance."); }
        if (role == "service")
        {
            if (metadata == hardware || !features.Contains("startup-custody-v1", StringComparer.Ordinal) || hardware != firmware)
            { throw new InvalidDataException("Native Service requires an explicit coherent composition."); }
            expected = metadata ? "private-service-custody-v1,service-metadata-only-v1" : temporary ? "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1" : battery ? "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1" : fan ? "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2" : mutation ? "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1" : observation ? "private-service-custody-v1,service-mailbox-observation-v1" : "private-service-custody-v1";
        }
        if (role == "agent")
        {
            // Each selected Agent contract in fixed order; every write requires the display query,
            // and the profile apply every write.
            string[] selected = [.. new (bool Selected, string Marker)[]
            {
                (agentBattery, "agent-battery-report-v1"),
                (agentDisplay, "session-display-query-partial-v1"),
                (agentWrite, "session-display-brightness-write-partial-v1"),
                (agentHdr, "session-display-hdr-write-partial-v1"),
                (agentRefresh, "session-display-refresh-write-partial-v1"),
                (agentColor, "session-display-color-write-partial-v1"),
                (agentProfile, "session-display-profile-apply-partial-v1"),
                (agentGpu, "session-gpu-apps-v1"),
            }.Where(entry => entry.Selected).Select(entry => entry.Marker)];
            expected = selected.Length == 0 ? "none" : string.Join(',', selected);
        }
        if (capabilities != expected) { throw new InvalidDataException("Native capabilities differ from the authenticated role composition."); }
    }

    internal static NativeArtifact Inspect(ImmutableArray<byte> image, string role, string source)
    {
        if (role is not ("service" or "agent" or NativePackageRecipe.GuardianRole)) { throw new InvalidDataException("Unknown native artifact role."); }
        using PEReader reader = new(image);
        var headers = reader.PEHeaders;
        if (image.Length is < 512 or > MaximumImageBytes
            || headers.CoffHeader.Machine != Machine.Amd64
            || (headers.CoffHeader.Characteristics & (Characteristics.ExecutableImage | Characteristics.Dll)) != Characteristics.ExecutableImage
            || headers.PEHeader is not { Magic: PEMagic.PE32Plus } pe
            || pe.CorHeaderTableDirectory.Size != 0 || pe.CorHeaderTableDirectory.RelativeVirtualAddress != 0
            || pe.DelayImportTableDirectory.Size != 0 || pe.DelayImportTableDirectory.RelativeVirtualAddress != 0)
        {
            throw new InvalidDataException("Native artifact requires a bounded x64 executable with no CLR or delay-import closure.");
        }
        var sections = headers.SectionHeaders.Where(s => s.Name == ".obid").ToArray();
        if (sections.Length != 1 || sections[0].VirtualSize is < 1 or > MaximumIdentityBytes
            || sections[0].SizeOfRawData < sections[0].VirtualSize)
        {
            throw new InvalidDataException("Native artifact has no unique compiled build identity.");
        }
        var section = sections[0];
        byte[] metadata = image.AsSpan().Slice(section.PointerToRawData, section.VirtualSize).ToArray();
        int schema = metadata.AsSpan().StartsWith("OpenBlade.NativeArtifact.v2\n"u8) ? 2 : 1;
        string[] fields = NativeCanonical.ParseLines(metadata, $"OpenBlade.NativeArtifact.v{schema}", schema == 2 ? 9 : 8);
        if (fields[0].Length != 65 + role.Length || fields[1] != role || fields[2] != "x86_64-pc-windows-msvc" || fields[3] != source
            || fields[0] != fields[0].ToLowerInvariant() || !fields[0].EndsWith("-" + role, StringComparison.Ordinal)
            || !NativeCanonical.IsHex(fields[0][..^(role.Length + 1)], 64)
            || fields[0][..64].All(c => c == '0')
            || fields[5].Length is < 1 or > 160 || !fields[5].StartsWith("rustc ", StringComparison.Ordinal)
            || fields[6] is not ("debug" or "release"))
        {
            throw new InvalidDataException("Native artifact build identity is unbound or differs from its authenticated role/build.");
        }
        string[] features = fields[4].Split(',', StringSplitOptions.RemoveEmptyEntries);
        if (string.Join(',', features.Order(StringComparer.Ordinal).Distinct(StringComparer.Ordinal)) != fields[4]
            || features.Any(f => f.Any(c => !char.IsAsciiLetterOrDigit(c) && c != '-'))
            || !features.Contains(role switch
            {
                "service" => "installed-service-candidate",
                NativePackageRecipe.GuardianRole => "service-fan-stop-guardian-host-v1",
                _ => "native-agent-entry-compile-check",
            }, StringComparer.Ordinal))
        {
            throw new InvalidDataException("Native artifact features do not admit the selected role.");
        }
        string capabilities = schema == 2 ? fields[7] : "none";
        RequireCapabilities(schema, role, features, capabilities);
        // The role images are a package's only app-local executables. Imports
        // must be reviewed inbox Windows system contracts (each links the C runtime
        // statically); dynamic optional integrations require their own later
        // loader/origin policy. No Microsoft-only CIG policy is installed.
        var imports = new SortedSet<string>(StringComparer.Ordinal);
        var directory = pe.ImportTableDirectory;
        if (directory.Size is < 20 or > 65536) { throw new InvalidDataException("Native import table is missing or unbounded."); }
        var table = reader.GetSectionData(directory.RelativeVirtualAddress).GetContent(0, directory.Size).AsSpan();
        bool terminated = false;
        for (int offset = 0; offset + 20 <= table.Length; offset += 20)
        {
            var entry = table.Slice(offset, 20);
            if (entry.IndexOfAnyExcept((byte)0) < 0) { terminated = true; break; }
            int nameRva = BinaryPrimitives.ReadInt32LittleEndian(entry[12..]);
            var nameBytes = reader.GetSectionData(nameRva).GetContent().AsSpan();
            int end = nameBytes.IndexOf((byte)0);
            if (end is < 1 or > 120 || nameBytes[..end].ContainsAnyExceptInRange((byte)0x21, (byte)0x7e))
            { throw new InvalidDataException("Invalid native import name."); }
            string name = Encoding.ASCII.GetString(nameBytes[..end]).ToLowerInvariant();
            if (!IsSystemImport(name)) { throw new InvalidDataException("Unreviewed external import contract."); }
            imports.Add(name);
        }
        if (!terminated) { throw new InvalidDataException("Unterminated native import table."); }
        return new(fields[0], role, fields[2], fields[3], fields[4], fields[5], fields[6], image.Length,
            Convert.ToHexStringLower(SHA256.HashData(image.AsSpan())), string.Join(',', imports), schema, capabilities);
    }

    private static bool IsSystemImport(string name) => name is "kernel32.dll" or "ntdll.dll" or "advapi32.dll"
        or "bcrypt.dll" or "crypt32.dll" or "user32.dll" or "userenv.dll" or "shell32.dll" or "ole32.dll"
        or "oleaut32.dll" or "ws2_32.dll" or "iphlpapi.dll" or "setupapi.dll" or "cfgmgr32.dll"
        or "powrprof.dll" or "wtsapi32.dll" or "secur32.dll" or "version.dll" or "wintrust.dll"
        or "combase.dll" or "bcryptprimitives.dll"
        or "psapi.dll" or "gdi32.dll" or "dwmapi.dll" or "comctl32.dll" or "comdlg32.dll"
        or "shlwapi.dll" or "hid.dll" or "winmm.dll" or "dbghelp.dll" or "msvcrt.dll"
        // Inbox Windows Color System: the Agent display query reads the active
        // profile (ColorProfileGetDisplayList/Default/UserScope) and
        // setColorProfile writes it (ColorProfile*DisplayAssociation,
        // ColorProfileSetDisplayDefaultAssociation, WcsSetUsePerUserProfiles).
        or "mscms.dll"
        // Inbox Windows Web Services XML reader: the Agent battery report parses
        // a bounded in-memory buffer (WsCreateReader/WsSetInput/WsReadNode/
        // WsGetReaderNode/WsFreeReader). No channel, proxy or network API.
        or "webservices.dll"
        || (name.StartsWith("api-ms-win-", StringComparison.Ordinal) && name.EndsWith(".dll", StringComparison.Ordinal)
            && name.All(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '.'));
}
