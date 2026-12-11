using System.Buffers.Binary;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Service's subscription refreshes decide whether the managed Agent
// admits a special key: it admits one only from a verified status that names
// the exact model and opens the slot. A verified status that withholds the
// slot keeps the verified model and admits no key. The Rust test
// native_subscription_frames_match_the_recorded_managed_agent_input records
// the refreshes as v92 status events; regenerate them with
// OPENBLADE_REGENERATE_NATIVE_SPECIAL_KEY_FRAMES. Each is decoded here through
// the managed codec and delivered, in recorded order, to the real loop.
public sealed partial class ServiceReactiveLightingLoopTests
{
    private const string NativeSpecialKeyFrames = "special-key-native-subscription-frames.json";

    private static readonly SpecialKeySlot[] NativeSpecialKeySlots =
        [SpecialKeySlot.M1, SpecialKeySlot.M2, SpecialKeySlot.M3, SpecialKeySlot.M4, SpecialKeySlot.M5];

    [Fact]
    public async Task NativeSubscriptionFramesControlSpecialKeyInputAdmission()
    {
        string path = Path.Combine(AppContext.BaseDirectory, NativeSpecialKeyFrames);
        JsonArray rows = JsonNode.Parse(File.ReadAllText(path))!["frames"]!.AsArray();
        // Admission first, then its withdrawal while still verified, then the
        // verification's withdrawal: each row changes an answer.
        Assert.Equal([true, false, false], rows.Select(row => (bool)row!["admitted"]!).ToArray());
        Assert.Equal([true, true, false], rows.Select(row => (bool)row!["verified"]!).ToArray());

        var client = new WatchClient();
        var factory = new RecordingSourceFactory();
        await using var loop = new ServiceReactiveLightingLoop(client, factory);
        using var cancellation = new CancellationTokenSource();
        Task running = loop.RunAsync(cancellation.Token);
        await WaitUntilAsync(() => factory.CreateCount == 1);
        Assert.False(factory.Last!.IsSpecialKeyInputAdmitted(SpecialKeySlot.M1));

        foreach (JsonNode? entry in rows)
        {
            string name = (string)entry!["name"]!;
            bool admitted = (bool)entry["admitted"]!;
            bool verified = (bool)entry["verified"]!;
            ServiceStatusSnapshot status = await DecodeNativeStatusAsync((string)entry["frame"]!);
            Assert.Equal(verified, status.DeviceVerified);
            RazerBladeInputDeviceKind kind =
                verified ? RazerBladeInputDeviceKind.Rz09_0581 : RazerBladeInputDeviceKind.Unsupported;
            client.Publish(status);
            await WaitUntilAsync(() =>
                factory.Last.IsSpecialKeyInputAdmitted(SpecialKeySlot.M1) == admitted
                && factory.Last.ReadVerifiedInputDeviceKind() == kind);
            Assert.All(
                NativeSpecialKeySlots,
                slot => Assert.Equal(admitted, factory.Last.IsSpecialKeyInputAdmitted(slot)));
            Assert.Equal(kind, factory.Last.ReadVerifiedInputDeviceKind());
            Assert.True(admitted || status.Capabilities?.SpecialKeyBindingsAccess is null, name);
        }

        cancellation.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => running);
    }

    private static async Task<ServiceStatusSnapshot> DecodeNativeStatusAsync(string frame)
    {
        byte[] json = Encoding.UTF8.GetBytes(frame);
        byte[] framed = new byte[json.Length + 4];
        BinaryPrimitives.WriteInt32LittleEndian(framed, json.Length);
        json.CopyTo(framed, 4);
        using var stream = new MemoryStream(framed, writable: false);
        ServiceStatusEvent decoded = Assert.IsType<ServiceStatusEvent>(
            await IpcMessageCodec.ReadServerFrameAsync(stream, CancellationToken.None));
        Assert.Equal(stream.Length, stream.Position);
        return decoded.Status;
    }
}
