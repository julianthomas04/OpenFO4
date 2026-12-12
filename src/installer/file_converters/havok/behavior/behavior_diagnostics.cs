namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// Collects the non-fatal findings of one file conversion: repeated warnings are counted, not repeated, objects of classes the
    /// installer does not decode are summarized per class, and so are objects it reads but deliberately leaves out of the output.
    /// </summary>
    public sealed class BehaviorDiagnostics
    {
        private readonly Dictionary<string, int> _warnings = new(StringComparer.Ordinal);
        private readonly SortedDictionary<string, int> _unsupported = new(StringComparer.Ordinal);
        private readonly SortedDictionary<string, int> _dropped = new(StringComparer.Ordinal);

        public void Warn(string message) => _warnings[message] = _warnings.GetValueOrDefault(message) + 1;

        /// <summary>Objects kept as opaque nodes, by Havok class name.</summary>
        public IReadOnlyDictionary<string, int> UnsupportedClasses => _unsupported;

        /// <summary>Records one object of a class that becomes an opaque node.</summary>
        public void Unsupported(string className) => _unsupported[className] = _unsupported.GetValueOrDefault(className) + 1;

        /// <summary>Records one object that is read but not converted and has no node in the output.</summary>
        public void Dropped(string className) => _dropped[className] = _dropped.GetValueOrDefault(className) + 1;

        /// <summary>One line per class with dropped objects (alphabetical), then the warnings in first-seen order.</summary>
        public IReadOnlyList<string> DataWarnings()
        {
            var lines = _dropped.Select(entry => $"Dropped class '{entry.Key}': {entry.Value} object(s) not converted").ToList();
            lines.AddRange(_warnings.Select(entry => entry.Value == 1 ? entry.Key : $"{entry.Key} (x{entry.Value})"));
            return lines;
        }

        /// <summary>One line per opaque class (alphabetical), then <see cref="DataWarnings"/>.</summary>
        public IReadOnlyList<string> Summary()
        {
            var lines = _unsupported.Select(entry => $"Unsupported class '{entry.Key}': {entry.Value} object(s) kept opaque").ToList();
            lines.AddRange(DataWarnings());
            return lines;
        }
    }
}
