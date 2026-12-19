using AssetConverter.Progress;

namespace AssetConverter.Pipeline
{
    /// <summary>
    /// Turns the bake's stdout into step progress: the announced total opens the step's bar, each progress line ticks the units since the
    /// previous one, and finishing the bake ticks the rest. Lines that are not protocol messages are ignored, so the engine's own logging
    /// can share the stream.
    /// </summary>
    internal sealed class PhysicsCacheProgress
    {
        private readonly int _phase;
        private readonly Action<string> _warn;
        private readonly object _lock = new();
        private long? _total;
        private long _reported;

        /// <param name="phase">The progress phase, which began without a total.</param>
        public PhysicsCacheProgress(int phase, Action<string>? warn = null)
        {
            _phase = phase;
            _warn = warn ?? Console.Error.WriteLine;
        }

        /// <summary>What the bake said when it ended, as far as it did; null until it does.</summary>
        public string? Summary { get; private set; }

        public void Handle(string line)
        {
            switch (PhysicsCacheProtocol.Parse(line))
            {
                case PhysicsCacheMessage.Total total:
                    AnnounceTotal(total.Units);
                    break;
                case PhysicsCacheMessage.Progress progress:
                    ReportDone(progress.Completed);
                    break;
                case PhysicsCacheMessage.UpToDate:
                    Summary = "already up to date";
                    break;
                case PhysicsCacheMessage.Done done:
                    Summary = $"built {done.Built:N0}, reused {done.Reused:N0} ({ByteFormat.Format(done.Bytes)}) in {done.Seconds:0.#} s";
                    break;
            }
        }

        /// <summary>The bake exited successfully: units after its last progress line are done too.</summary>
        public void Complete() => ReportDone(null);

        private void AnnounceTotal(long units)
        {
            lock (_lock)
            {
                if (_total is not null)
                {
                    _warn($"WARNING: ignoring a second physics cache total of {units:N0}; the step's progress is based on the first, {_total:N0}.");
                    return;
                }
                _total = units;
                InstallProgress.AddTotal(_phase, units);
                InstallProgress.SealTotal(_phase);
            }
        }

        /// <summary>Ticks the units done since the last report, up to the total; <c>null</c> means all of them.</summary>
        private void ReportDone(long? done)
        {
            long delta;
            lock (_lock)
            {
                if (_total is not { } total)
                {
                    if (done is not null)
                        _warn("WARNING: ignoring a physics cache progress line that came before the total.");
                    return;
                }
                delta = Math.Min(done ?? total, total) - _reported;
                if (delta <= 0) return;
                _reported += delta;
                InstallProgress.Tick(_phase, delta);
            }
        }
    }
}
