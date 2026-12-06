using Stopwatch = System.Diagnostics.Stopwatch;
using System.Globalization;
using System.Reflection;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using ParticleReference;
using ValveResourceFormat.Particles;

const string Usage = "ParticleReference <manifest.json> <events.ndjson> <new-report.json> <tick-rate> <tick[,tick...]> <base.vpk> [additional.vpk ...] [--native-program-report report.json] [--catalog catalog.json] [--root-index roots.json]";
if (args.Length < 6
    || !float.TryParse(args[3], NumberStyles.Float, CultureInfo.InvariantCulture, out var tickRate)
    || tickRate is < 1 or > 1000 || !float.IsFinite(tickRate))
{
    Console.Error.WriteLine(Usage);
    return 2;
}

var ticks = new SortedSet<int>();
foreach (var value in args[4].Split(','))
{
    if (!int.TryParse(value, NumberStyles.Integer, CultureInfo.InvariantCulture, out var tick))
    {
        Console.Error.WriteLine(Usage);
        return 2;
    }
    ticks.Add(tick);
}

try
{
    var reportPath = Path.GetFullPath(args[2]);
    if (File.Exists(reportPath) || Directory.Exists(reportPath))
        throw new IOException($"Report path already exists: {reportPath}");
    var started = Stopwatch.StartNew();
    using var manifestFile = File.OpenRead(args[0]);
    using var manifest = JsonDocument.Parse(manifestFile);
    var definitions = manifest.RootElement.GetProperty("observed").EnumerateObject()
        .ToDictionary(item => item.Value.GetProperty("id").GetString()!, item => item.Name, StringComparer.Ordinal);
    using var packets = Trace.Read(args[1]).GetEnumerator();
    var hasPacket = packets.MoveNext();
    if (!hasPacket || ticks.Min < packets.Current.Tick)
        throw new InvalidDataException("The sample starts before the first particle event in the trace.");
    var firstTick = packets.Current.Tick;
    var optionsStart = Array.FindIndex(args, 5, argument => argument.StartsWith("--", StringComparison.Ordinal));
    if (optionsStart < 0)
        optionsStart = args.Length;
    var inputArchives = args[5..optionsStart];
    byte[]? nativeProgramBytes = null;
    HashSet<string>? included = null;
    string? rootIndex = null;
    for (var index = optionsStart; index < args.Length; index += 2)
    {
        if (index + 1 == args.Length)
            throw new ArgumentException(Usage);
        switch (args[index])
        {
            case "--native-program-report" when nativeProgramBytes is null:
                nativeProgramBytes = File.ReadAllBytes(args[index + 1]);
                break;
            case "--catalog" when included is null:
                using (var catalog = JsonDocument.Parse(File.ReadAllBytes(args[index + 1])))
                {
                    included = catalog.RootElement.EnumerateArray()
                        .Select(entry => entry.GetProperty("source").GetString()
                            ?? throw new InvalidDataException("Missing particle source in catalog."))
                        .ToHashSet(StringComparer.Ordinal);
                }
                break;
            case "--root-index" when rootIndex is null:
                rootIndex = args[index + 1];
                break;
            default:
                throw new ArgumentException(Usage);
        }
    }
    if (inputArchives.Length == 0)
        throw new ArgumentException(Usage);
    if (rootIndex is not null)
    {
        using var index = JsonDocument.Parse(File.ReadAllBytes(rootIndex));
        var assets = manifest.RootElement.GetProperty("assets");
        foreach (var root in index.RootElement.EnumerateObject())
        {
            if (included is not null && !included.Contains(root.Name))
                continue;
            if (!assets.TryGetProperty(root.Name, out _))
                throw new InvalidDataException($"Root index does not match manifest at {root.Name}.");
            var id = root.Value.GetProperty("id").GetString()!;
            if (!definitions.TryAdd(id, root.Name) && definitions[id] != root.Name)
                throw new InvalidDataException($"Conflicting particle ID {id} at {root.Name}.");
        }
    }
    using var nativePrograms = nativeProgramBytes is null ? null : JsonDocument.Parse(nativeProgramBytes);
    var log = new ReferenceLog();
    using var loader = new ArchiveLoader(log);
    foreach (var path in inputArchives)
        loader.AddPackageToSearch(path);

    var playback = new Playback(loader, log, definitions, included, 1f / tickRate, firstTick);
    var samples = new List<object>(ticks.Count);
    var eventCounts = new SortedDictionary<int, int>();
    int lastEventTick = firstTick;
    for (var tick = firstTick; ; tick++)
    {
        while (hasPacket && packets.Current.Tick == tick)
        {
            var packet = packets.Current;
            var kind = (int)packet.Kind;
            eventCounts[kind] = eventCounts.GetValueOrDefault(kind) + 1;
            lastEventTick = packet.Tick;
            playback.Apply(packet);
            hasPacket = packets.MoveNext();
        }
        playback.Advance(tick);
        if (ticks.Contains(tick))
            samples.Add(playback.Sample(tick));
        if (tick == ticks.Max)
            break;
    }

    var timing = started.Elapsed;
    var inventory = GraphInventory.Read(manifest.RootElement, loader);
    var sourceAudit = new SortedDictionary<string, JsonElement>(StringComparer.Ordinal);
    foreach (var key in new[] { "unresolved", "particle_messages", "undecodable_messages", "creates_without_resource",
        "missing_dependencies", "incomplete_dependencies" })
    {
        if (manifest.RootElement.TryGetProperty(key, out var value))
            sourceAudit.Add(key, value);
    }
    var archives = inputArchives.Select(path =>
    {
        using var vpk = File.OpenRead(path);
        return new { Name = Path.GetFileName(path), vpk.Length, Sha256 = Convert.ToHexString(SHA256.HashData(vpk)) };
    }).ToArray();
    var report = new
    {
        FirstTick = firstTick,
        LastTick = ticks.Max,
        LastEventTick = lastEventTick,
        TickRate = tickRate,
        Seconds = timing.TotalSeconds,
        Source2Viewer = typeof(ParticleSystemSimulation).Assembly
            .GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion,
        Archives = archives,
        ManifestResources = definitions.Count,
        SourceAudit = sourceAudit,
        GraphInventory = inventory,
        EventCounts = eventCounts,
        playback.PeakActive,
        playback.MissingCreateId,
        playback.ReusedWithoutRelease,
        playback.CommandsOutsideKnownLifetime,
        playback.UnmatchedScopedDestroys,
        log.ArchiveMessages,
        playback.Resources,
        NativeCoverage = nativePrograms is null ? null : CompareNativePrograms(definitions, nativePrograms.RootElement),
        NativeProgramReportSha256 = nativeProgramBytes is null ? null : Convert.ToHexString(SHA256.HashData(nativeProgramBytes)),
        Samples = samples,
    };
    var options = new JsonSerializerOptions
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        IncludeFields = true,
        NumberHandling = JsonNumberHandling.AllowNamedFloatingPointLiterals,
    };
    var pendingPath = Path.Combine(Path.GetDirectoryName(reportPath)!, $".particle-{Guid.NewGuid():N}.tmp");
    var output = new FileStream(pendingPath, FileMode.CreateNew, FileAccess.Write);
    try
    {
        using (output)
            JsonSerializer.Serialize(output, report, options);
        File.Move(pendingPath, reportPath);
    }
    finally
    {
        File.Delete(pendingPath);
    }
    Console.WriteLine($"{playback.Resources.Count}/{definitions.Count} resources observed through tick {ticks.Max}; {timing.TotalSeconds:F2}s setup and simulation");
    return 0;
}
catch (Exception error) when (error is not OutOfMemoryException)
{
    Console.Error.WriteLine(error);
    return 1;
}

static SortedDictionary<string, object> CompareNativePrograms(Dictionary<string, string> definitions, JsonElement programs)
{
    var coverage = new SortedDictionary<string, object>(StringComparer.Ordinal);
    foreach (var (id, definition) in definitions)
    {
        JsonElement? program = programs.TryGetProperty(id, out var entry) ? entry : null;
        coverage.Add(id, new
        {
            Definition = definition,
            Compiled = program.HasValue,
            Layers = program?.GetProperty("layers").GetArrayLength() ?? 0,
            Unsupported = program?.GetProperty("unsupported"),
        });
    }
    return coverage;
}
