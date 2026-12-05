using System.Numerics;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace ParticleReference;

// These numbers and field names come from extractor's audit-particles trace.
enum Command
{
    Create = 0,
    Bind = 5,
    Destroy = 7,
    DestroyInvolving = 8,
    Release = 9,
    DestroyNamed = 23,
    Transform = 27,
}

sealed record CreateInfo(string? Id, uint? Owner, int? AttachType, string? Configuration);
sealed record ControlTransform([property: JsonRequired] int Point, float?[]? Position, float?[]? Orientation,
    float? InterpolationInterval);
sealed record ControlBinding([property: JsonRequired] int Point, uint? Handle, int? AttachType, int? Attachment,
    float?[]? Fallback);
sealed record DestroyInfo(bool Immediate, uint? Handle, string? Id, bool PlayEndcap);
sealed record TraceEvent(
    [property: JsonRequired] int Tick,
    [property: JsonRequired] uint Index,
    [property: JsonRequired] Command Kind,
    CreateInfo? Create, ControlTransform? Transform, ControlBinding? Binding, DestroyInfo? Destroy);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.SnakeCaseLower)]
[JsonSerializable(typeof(TraceEvent))]
partial class TraceJson : JsonSerializerContext;

static class Trace
{
    public static IEnumerable<TraceEvent> Read(string path)
    {
        int? previousTick = null;
        var lineNumber = 0;
        foreach (var line in File.ReadLines(path))
        {
            lineNumber++;
            TraceEvent packet;
            try
            {
                packet = JsonSerializer.Deserialize(line, TraceJson.Default.TraceEvent)
                    ?? throw new JsonException("Expected a particle event object.");
            }
            catch (JsonException error)
            {
                throw new InvalidDataException($"{path}:{lineNumber}: invalid particle event", error);
            }
            if (previousTick is { } tick && packet.Tick < tick)
                throw new InvalidDataException($"{path}:{lineNumber}: tick {packet.Tick} follows {tick}");
            previousTick = packet.Tick;
            yield return packet;
        }
    }

    public static Vector3? Position(float?[]? value) => value is [float x, float y, float z]
        && float.IsFinite(x) && float.IsFinite(y) && float.IsFinite(z) ? new(x, y, z) : null;

    public static Quaternion? Rotation(float?[]? value)
    {
        if (value is not [float x, float y, float z, float w])
            return null;
        var rotation = new Quaternion(x, y, z, w);
        var length = rotation.LengthSquared();
        return length > 0 && float.IsFinite(length) ? Quaternion.Normalize(rotation) : null;
    }
}
