using Microsoft.Extensions.Logging;

namespace ParticleReference;

sealed class ReferenceLog : ILogger
{
    public SortedSet<string> ArchiveMessages { get; } = new(StringComparer.Ordinal);
    public SortedSet<string>? CurrentEffect { get; set; }
    public bool IsEnabled(LogLevel level) => level is >= LogLevel.Warning and < LogLevel.None;
    public IDisposable? BeginScope<T>(T state) where T : notnull => null;

    public void Log<T>(LogLevel level, EventId id, T state, Exception? error, Func<T, Exception?, string> format)
    {
        if (IsEnabled(level))
            (CurrentEffect ?? ArchiveMessages).Add(format(state, error));
    }
}
