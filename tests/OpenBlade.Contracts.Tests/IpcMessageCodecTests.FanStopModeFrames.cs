using System.Buffers.Binary;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Contracts.Tests;

public sealed partial class IpcMessageCodecTests
{
    // Shared with the native Service's dispatcher test (`readiness_tests/fan_stop.rs`).
    [Fact]
    public async Task FanStop_ModeFramesMatchTheNativeService()
    {
        JsonArray frames = JsonNode.Parse(await File.ReadAllTextAsync(
            Path.Combine(AppContext.BaseDirectory, "fan-stop-mode-frames.json")))!.AsArray();
        Assert.Equal([1, 0], frames.Select(frame => (int)frame!["request"]!["mode"]!));
        foreach (JsonNode? frame in frames)
        {
            JsonNode expected = frame!["request"]!;
            var request = new SetFanStopModeRequest(OpenBladeIpc.ProtocolVersion,
                Guid.Parse((string)expected["requestId"]!),
                (FanStopMode)(int)expected["mode"]!);
            using MemoryStream written = new();
            await IpcMessageCodec.WriteRequestAsync(written, request, default);
            Assert.True(JsonNode.DeepEquals(expected, FramedJsonObject(written)),
                FramedJsonObject(written).ToJsonString());

            byte[] body = Encoding.UTF8.GetBytes(frame["reply"]!.ToJsonString());
            byte[] framed = new byte[4 + body.Length];
            BinaryPrimitives.WriteInt32LittleEndian(framed, body.Length);
            body.CopyTo(framed, 4);
            using MemoryStream reply = new(framed);
            var response = Assert.IsType<ServiceResponse>(
                await IpcMessageCodec.ReadServerFrameAsync(reply, default));
            Assert.Equal(request.RequestId, response.RequestId);
            Assert.True(response.Success);
            Assert.Equal(ControlOperationStatus.Blocked, response.Result?.Status);
        }
    }
}
