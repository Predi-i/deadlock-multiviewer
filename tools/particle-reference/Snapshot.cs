using System.Numerics;
using ValveResourceFormat.Particles;

namespace ParticleReference;

sealed record ParticleSample(int Id, float Age, float Lifetime, Vector3 Position, Vector3 PreviousPosition,
    Vector3 Color, float Radius, float Alpha, float AlphaAlternate, Vector3 Rotation, Vector3 Normal,
    int Sequence, int SecondSequence);

sealed record SystemSample(string Definition, float Age, float RequestedAge, int ParticleCount,
    Vector3 ControlPointZero, Vector3 LocalMin, Vector3 LocalMax,
    ParticleSample[] Particles, SystemSample[] Children)
{
    public static SystemSample Read(ParticleSystemSimulation system)
    {
        var current = system.Particles.Current;
        var samples = new ParticleSample[current.Length];
        for (var index = 0; index < samples.Length; index++)
        {
            samples[index] = new(
                current.ReadInteger(ParticleField.ParticleId, index),
                current.Time - current.ReadFloat(ParticleField.CreationTime, index),
                current.ReadFloat(ParticleField.LifeDuration, index),
                current.ReadVector(ParticleField.Position, index),
                current.ReadVector(ParticleField.PositionPrevious, index),
                current.ReadVector(ParticleField.Color, index),
                current.ReadFloat(ParticleField.Radius, index),
                current.ReadFloat(ParticleField.Alpha, index),
                current.ReadFloat(ParticleField.AlphaAlternate, index),
                new(current.ReadFloat(ParticleField.Pitch, index), current.ReadFloat(ParticleField.Yaw, index),
                    current.ReadFloat(ParticleField.Roll, index)),
                current.ReadVector(ParticleField.Normal, index),
                current.ReadInteger(ParticleField.SequenceNumber, index),
                current.ReadInteger(ParticleField.SecondSequenceNumber, index));
        }

        var bounds = system.LocalBoundingBox;
        return new(system.Name, system.RenderState.StartedAge, system.RenderState.RequestedAge, samples.Length,
            system.MainControlPoint.Position, bounds.Min, bounds.Max, samples,
            system.Children.Select(Read).ToArray());
    }
}
