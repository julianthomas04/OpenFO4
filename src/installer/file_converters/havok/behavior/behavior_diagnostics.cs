namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// Collects the non-fatal findings of one file conversion: repeated warnings are counted, not repeated, and objects of classes
    /// the installer does not decode are summarized per class.
    /// </summary>
    public sealed class BehaviorDiagnostics
    {
        private readonly Dictionary<string, int> _warnings = new(StringComparer.Ordinal);
        private readonly SortedDictionary<string, int> _unsupported = new(StringComparer.Ordinal);

        public void Warn(string message) => _warnings[message] = _warnings.GetValueOrDefault(message) + 1;

        /// <summary>Objects kept opaque or skipped, by Havok class name.</summary>
        public IReadOnlyDictionary<string, int> UnsupportedClasses => _unsupported;

        /// <summary>Records one object of a class that is kept opaque or skipped.</summary>
        public void Unsupported(string className) => _unsupported[className] = _unsupported.GetValueOrDefault(className) + 1;

        /// <summary>One line per unsupported class (alphabetical), then the warnings in first-seen order.</summary>
        public IReadOnlyList<string> Summary()
        {
            var lines = _unsupported.Select(entry => $"Unsupported class '{entry.Key}': {entry.Value} object(s) kept opaque").ToList();
            lines.AddRange(_warnings.Select(entry => entry.Value == 1 ? entry.Key : $"{entry.Key} (x{entry.Value})"));
            return lines;
        }
    }
}
