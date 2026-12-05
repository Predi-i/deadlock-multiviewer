using Microsoft.Extensions.Logging;
using ValveResourceFormat;
using ValveResourceFormat.IO;

namespace ParticleReference;

// VRF's simulation shares read-only definitions and model data across instances.
sealed class ArchiveLoader(ILogger logger) : GameFileLoader(null, null, logger)
{
    private readonly Dictionary<string, Resource> resources = new(StringComparer.Ordinal);

    public override Resource? LoadFile(string file)
    {
        if (resources.TryGetValue(file, out var cached))
            return cached;
        var resource = base.LoadFile(file);
        if (resource is not null)
            resources.Add(file, resource);
        return resource;
    }

    public Resource? ReadForInventory(string path) => base.LoadFile(path + CompiledFileSuffix);

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            foreach (var resource in resources.Values)
                resource.Dispose();
            resources.Clear();
        }
        base.Dispose(disposing);
    }
}
