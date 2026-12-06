using ValveResourceFormat.Particles;
using ValveResourceFormat.ResourceTypes;

namespace ParticleReference;

sealed class Coverage(string id, string? definition)
{
    public string Id { get; } = id;
    public string? Definition { get; } = definition;
    public int Creates { get; set; }
    public int Started { get; set; }
    public int Failed { get; set; }
    public int Finished { get; set; }
    public int Releases { get; set; }
    public int Destroys { get; set; }
    public int DestroysWithoutMode { get; set; }
    public int BoundWithoutTransform { get; set; }
    public int FallbackPositions { get; set; }
    public int InvalidTransforms { get; set; }
    public int InterpolatedTransforms { get; set; }
    public int OwnerBindings { get; set; }
    public int Configurations { get; set; }
    public SortedDictionary<int, int> OtherCommands { get; } = [];
    public SortedSet<string> Messages { get; } = new(StringComparer.Ordinal);
}

enum StopMode { None, Stop, Endcap, Immediate }

sealed class Instance(long serial, TraceEvent packet, Coverage coverage, ParticleSystemSimulation? system)
{
    public long Serial { get; } = serial;
    public TraceEvent Create { get; } = packet;
    public Coverage Coverage { get; } = coverage;
    public ParticleSystemSimulation? System { get; set; } = system;
    public StopMode Stop { get; set; }
    public Dictionary<int, uint> Bindings { get; } = [];

    public bool Involves(uint handle) => Create.Create?.Owner == handle || Bindings.ContainsValue(handle);
}

sealed class Playback(ArchiveLoader loader, ReferenceLog log, Dictionary<string, string> definitions,
    HashSet<string>? included, float step, int firstTick)
{
    // Release detaches a network index. The old simulation remains active until its particles finish.
    private readonly Dictionary<uint, Instance> slots = [];
    private readonly List<Instance> active = [];
    private long serial;
    public int PeakActive { get; private set; }
    public int MissingCreateId { get; private set; }
    public int ReusedWithoutRelease { get; private set; }
    public SortedDictionary<int, int> CommandsOutsideKnownLifetime { get; } = [];
    public SortedDictionary<int, int> UnmatchedScopedDestroys { get; } = [];
    public SortedDictionary<string, Coverage> Resources { get; } = new(StringComparer.Ordinal);

    public void Apply(TraceEvent packet)
    {
        if (packet.Kind == Command.Create)
        {
            Create(packet);
            return;
        }
        if (packet.Kind is Command.DestroyInvolving or Command.DestroyNamed)
        {
            DestroyByScope(packet);
            return;
        }
        if (!slots.TryGetValue(packet.Index, out var instance))
        {
            Increment(CommandsOutsideKnownLifetime, packet.Kind);
            return;
        }

        var coverage = instance.Coverage;
        switch (packet.Kind)
        {
            case Command.Transform when packet.Transform is { } transform:
                Transform(instance, transform);
                break;
            case Command.Bind when packet.Binding is { } binding:
                Bind(instance, binding);
                break;
            case Command.Destroy:
                Stop(instance, packet.Destroy);
                break;
            case Command.Release:
                coverage.Releases++;
                slots.Remove(packet.Index);
                break;
            default:
                Increment(coverage.OtherCommands, packet.Kind);
                break;
        }
    }

    private void DestroyByScope(TraceEvent packet)
    {
        if (packet.Destroy is not { Handle: uint handle } destroy || handle == 0xffffff
            || (packet.Kind == Command.DestroyNamed && destroy.Id is null))
        {
            Increment(UnmatchedScopedDestroys, packet.Kind);
            return;
        }
        var matches = 0;
        // Live and released simulations can both carry the old owner or attachment.
        foreach (var instance in active)
        {
            if (packet.Kind == Command.DestroyNamed
                ? instance.Coverage.Id != destroy.Id || instance.Create.Create?.Owner != handle
                : !instance.Involves(handle))
                continue;
            Stop(instance, destroy);
            matches++;
        }
        if (matches == 0)
            Increment(UnmatchedScopedDestroys, packet.Kind);
    }

    private static void Stop(Instance instance, DestroyInfo? destroy)
    {
        instance.Coverage.Destroys++;
        if (destroy is null)
            instance.Coverage.DestroysWithoutMode++;
        var mode = destroy switch
        {
            null or { Immediate: true } => StopMode.Immediate,
            { PlayEndcap: true } => StopMode.Endcap,
            _ => StopMode.Stop,
        };
        if (mode > instance.Stop)
            instance.Stop = mode;
    }

    private void Create(TraceEvent packet)
    {
        if (slots.Remove(packet.Index))
            ReusedWithoutRelease++;
        if (packet.Create is not { Id: { } id } create)
        {
            MissingCreateId++;
            return;
        }
        if (!Resources.TryGetValue(id, out var coverage))
        {
            coverage = new(id, definitions.GetValueOrDefault(id));
            Resources.Add(id, coverage);
        }

        coverage.Creates++;
        if (create.Owner.HasValue || create.AttachType.HasValue)
            coverage.OwnerBindings++;
        if (!string.IsNullOrEmpty(create.Configuration))
            coverage.Configurations++;

        ParticleSystemSimulation? system = null;
        if (coverage.Definition is { } definition && (included is null || included.Contains(definition)))
        {
            log.CurrentEffect = coverage.Messages;
            try
            {
                if (loader.LoadFileCompiled(definition)?.DataBlock is not ParticleSystem data)
                    throw new InvalidDataException($"No particle definition in {definition}");
                system = new(data, loader, log);
            }
            catch (Exception error) when (error is not OutOfMemoryException)
            {
                RecordFailure(coverage, "create", packet.Tick, error);
            }
            finally
            {
                log.CurrentEffect = null;
            }
        }

        var instance = new Instance(++serial, packet, coverage, system);
        slots.Add(packet.Index, instance);
        if (system is not null)
        {
            active.Add(instance);
            PeakActive = Math.Max(PeakActive, active.Count);
        }
    }

    private static void Transform(Instance instance, ControlTransform transform)
    {
        var position = Trace.Position(transform.Position);
        var rotation = Trace.Rotation(transform.Orientation);
        if (transform.InterpolationInterval is > 0)
            instance.Coverage.InterpolatedTransforms++;
        if ((uint)transform.Point > ParticleSystemState.MaxControlPoint
            || (position is null && rotation is null)
            || (transform.Position is not null && position is null)
            || (transform.Orientation is not null && rotation is null))
        {
            instance.Coverage.InvalidTransforms++;
            if ((uint)transform.Point > ParticleSystemState.MaxControlPoint)
                return;
        }
        if (instance.System?.RenderState is not { } state)
            return;
        if (position is { } value)
            state.SetControlPointValue(transform.Point, value);
        if (rotation is { } direction)
            state.SetControlPointRotation(transform.Point, direction);
    }

    private static void Bind(Instance instance, ControlBinding binding)
    {
        if ((uint)binding.Point <= ParticleSystemState.MaxControlPoint)
        {
            if (binding.Handle is uint handle && handle != 0xffffff)
                instance.Bindings[binding.Point] = handle;
            else
                instance.Bindings.Remove(binding.Point);
        }
        // The diagnostic trace has handles and attachment indices, but no entity pose stream.
        if ((uint)binding.Point <= ParticleSystemState.MaxControlPoint
            && Trace.Position(binding.Fallback) is { } position)
        {
            instance.Coverage.FallbackPositions++;
            instance.System?.RenderState.SetControlPointValue(binding.Point, position);
        }
        else
        {
            instance.Coverage.BoundWithoutTransform++;
        }
    }

    public void Advance(int tick)
    {
        var worldTime = (tick - (long)firstTick) * step;
        var survivors = 0;
        for (var index = 0; index < active.Count; index++)
        {
            var instance = active[index];
            if (instance.Stop == StopMode.Immediate)
            {
                instance.System = null;
                continue;
            }
            var system = instance.System!;
            log.CurrentEffect = instance.Coverage.Messages;
            try
            {
                if (instance.Create.Tick == tick)
                {
                    system.Start();
                    instance.Coverage.Started++;
                }
                if (instance.Stop == StopMode.Stop)
                    system.Stop();
                else if (instance.Stop == StopMode.Endcap)
                    system.PlayEndCap();
                instance.Stop = StopMode.None;
                system.Update(step, worldTime);
                if (system.IsFinished())
                {
                    instance.Coverage.Finished++;
                    instance.System = null;
                }
                else
                    active[survivors++] = instance;
            }
            catch (Exception error) when (error is not OutOfMemoryException)
            {
                RecordFailure(instance.Coverage, "advance", tick, error);
                instance.System = null;
            }
            finally
            {
                log.CurrentEffect = null;
            }
        }
        active.RemoveRange(survivors, active.Count - survivors);
    }

    public object Sample(int tick) => new
    {
        Tick = tick,
        Instances = active.Select(instance => new
        {
            instance.Serial,
            instance.Create.Index,
            CreateTick = instance.Create.Tick,
            ResourceId = instance.Coverage.Id,
            instance.Create.Create,
            Released = !slots.TryGetValue(instance.Create.Index, out var bound) || bound != instance,
            System = SystemSample.Read(instance.System!),
        }).ToArray(),
    };

    private static void Increment(SortedDictionary<int, int> counts, Command kind)
        => counts[(int)kind] = counts.GetValueOrDefault((int)kind) + 1;

    private static void RecordFailure(Coverage coverage, string phase, int tick, Exception error)
    {
        coverage.Failed++;
        coverage.Messages.Add($"{phase} at tick {tick}: {error.GetType().Name}: {error.Message}");
    }
}
