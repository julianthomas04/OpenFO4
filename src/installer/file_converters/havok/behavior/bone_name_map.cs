namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// Turns Havok bone indices of the unit's animation skeleton into bone names. Index -1 means "no bone"; an index past the
    /// skeleton (data authored for a larger skeleton) is dropped with a warning.
    /// </summary>
    public sealed class BoneNameMap
    {
        private readonly IReadOnlyList<string> _names;
        private readonly BehaviorDiagnostics _diagnostics;

        public BoneNameMap(IReadOnlyList<string> boneNames, BehaviorDiagnostics diagnostics)
        {
            _names = boneNames ?? throw new ArgumentNullException(nameof(boneNames));
            _diagnostics = diagnostics ?? throw new ArgumentNullException(nameof(diagnostics));
            var duplicate = boneNames.GroupBy(n => n, StringComparer.Ordinal).FirstOrDefault(g => g.Count() > 1);
            if (duplicate is not null)
                throw new HavokDuplicateBoneNameException(duplicate.Key);
        }

        public string? Name(int index, string what)
        {
            if (index == -1) return null;
            if (index >= 0 && index < _names.Count) return _names[index];
            _diagnostics.Warn($"{what}: bone index {index} outside the {_names.Count}-bone skeleton dropped");
            return null;
        }

        /// <summary>Weights by bone name in skeleton order.</summary>
        public IReadOnlyDictionary<string, float> Weights(IReadOnlyList<float> weightsByIndex, string what)
        {
            ArgumentNullException.ThrowIfNull(weightsByIndex);
            int mapped = Math.Min(weightsByIndex.Count, _names.Count);
            var weights = new Dictionary<string, float>(mapped, StringComparer.Ordinal);
            for (int i = 0; i < mapped; i++)
                weights.Add(_names[i], weightsByIndex[i]);
            if (weightsByIndex.Count > mapped)
                _diagnostics.Warn($"{what}: {weightsByIndex.Count - mapped} weight(s) for bones beyond the {_names.Count}-bone skeleton dropped");
            return weights;
        }

        public IReadOnlyList<string> Names(IReadOnlyList<short> indices, string what)
        {
            ArgumentNullException.ThrowIfNull(indices);
            return indices.Select(index => Name(index, what)).OfType<string>().ToList();
        }

        /// <summary>Each bone mapped to its partner; entries whose bone or partner is outside the skeleton are dropped with a warning.</summary>
        public IReadOnlyDictionary<string, string> Pairs(IReadOnlyList<short> partnerByIndex, string what)
        {
            ArgumentNullException.ThrowIfNull(partnerByIndex);
            var pairs = new Dictionary<string, string>(StringComparer.Ordinal);
            for (int i = 0; i < partnerByIndex.Count; i++)
            {
                string? bone = Name(i, what);
                string? partner = Name(partnerByIndex[i], what);
                if (bone is not null && partner is not null)
                    pairs.Add(bone, partner);
            }
            return pairs;
        }
    }
}
