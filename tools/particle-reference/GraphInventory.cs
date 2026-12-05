using System.Text.Json;
using ValveKeyValue;
using ValveResourceFormat.Particles;
using ValveResourceFormat.ResourceTypes;
using ValveResourceFormat.Serialization.KeyValues;

namespace ParticleReference;

sealed record FunctionEntry(string Group, int Index, string Class, bool Disabled, bool? Registered);
sealed record ChildEntry(string Definition, bool Enabled);
sealed record DefinitionEntry(FunctionEntry[] Functions, ChildEntry[] Children, string? Error);

static class GraphInventory
{
    public static SortedDictionary<string, DefinitionEntry> Read(JsonElement manifest, ArchiveLoader loader)
    {
        var result = new SortedDictionary<string, DefinitionEntry>(StringComparer.Ordinal);
        if (!manifest.TryGetProperty("assets", out var assets))
            return result;

        foreach (var asset in assets.EnumerateObject())
        {
            var path = asset.Name;
            if (!path.EndsWith(".vpcf", StringComparison.Ordinal))
                continue;
            try
            {
                using var resource = loader.ReadForInventory(path);
                if (resource?.DataBlock is not ParticleSystem definition)
                    throw new InvalidDataException("Particle definition absent from the archive set.");
                result.Add(path, Inspect(definition));
            }
            catch (Exception error) when (error is not OutOfMemoryException)
            {
                result.Add(path, new([], [], $"{error.GetType().Name}: {error.Message}"));
            }
        }
        return result;
    }

    private static DefinitionEntry Inspect(ParticleSystem definition)
    {
        var entries = new List<FunctionEntry>();
        void Add(string group, IEnumerable<KVObject> functions, Func<string, bool>? isRegistered)
        {
            var index = 0;
            foreach (var function in functions)
            {
                var name = function.GetStringProperty("_class");
                entries.Add(new(group, index++, name, function.GetBooleanProperty("m_bDisableOperator"),
                    isRegistered?.Invoke(name)));
            }
        }

        Add("pre_emission", definition.GetPreEmissionOperators(), ParticleSupportInfo.IsPreEmissionOperatorSupported);
        Add("emitter", definition.GetEmitters(), ParticleSupportInfo.IsEmitterSupported);
        Add("initializer", definition.GetInitializers(), ParticleSupportInfo.IsInitializerSupported);
        Add("operator", definition.GetOperators(), ParticleSupportInfo.IsOperatorSupported);
        Add("force_generator", definition.GetForceGenerators(), ParticleSupportInfo.IsForceGeneratorSupported);
        Add("constraint", definition.GetConstraints(), ParticleSupportInfo.IsConstraintSupported);
        Add("renderer", definition.GetRenderers(), null);
        return new(entries.ToArray(), definition.GetChildren().Select(child =>
            new ChildEntry(child.GetStringProperty("m_ChildRef"), definition.IsChildEnabled(child))).ToArray(), null);
    }
}
