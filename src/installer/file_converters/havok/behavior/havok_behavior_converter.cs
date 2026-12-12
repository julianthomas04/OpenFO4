namespace AssetConverter.Havok.Behavior
{
    public enum HavokBehaviorFileKind
    {
        Project,
        Character,
        Behavior,
    }

    /// <param name="Warnings">Non-fatal findings: unsupported classes kept opaque (one line per class) and data that was dropped.</param>
    public sealed record HavokBehaviorConversion(HavokBehaviorFileKind Kind, IBehaviorDocument Document, IReadOnlyList<string> Warnings)
    {
        public string ToJson() => BehaviorJson.Serialize(Document);
    }

    /// <summary>
    /// Converts one Havok project (hkbProjectData), character (hkbCharacterData) or behavior graph (hkbBehaviorGraph) packfile into its
    /// JSON document. Bone indices become names of <c>boneNames</c>, the unit's animation skeleton in Havok bone order.
    /// </summary>
    public static class HavokBehaviorConverter
    {
        private static readonly IReadOnlyDictionary<string, HavokBehaviorFileKind> KindsByRootClass = new Dictionary<string, HavokBehaviorFileKind>(StringComparer.Ordinal)
        {
            [ProjectDataReader.ProjectClass] = HavokBehaviorFileKind.Project,
            [CharacterDataReader.CharacterClass] = HavokBehaviorFileKind.Character,
            [BehaviorGraphReader.GraphClass] = HavokBehaviorFileKind.Behavior,
        };

        /// <param name="file">Source path written to the document, '/' separated, relative to the unit folder.</param>
        public static HavokBehaviorConversion Convert(byte[] data, string file, IReadOnlyList<string> boneNames) =>
            Convert(data, file, boneNames, BehaviorDecoderRegistry.Default);

        public static HavokBehaviorConversion Convert(byte[] data, string file, IReadOnlyList<string> boneNames, BehaviorDecoderRegistry registry)
        {
            ArgumentNullException.ThrowIfNull(file);
            var pack = HavokPackfile.Load(data);
            var root = DocumentRoot(pack)
                ?? throw new HavokUnsupportedClassException("behavior file root", string.Join(", ", HavokRootLevelContainer.Variants(pack).Select(v => v.ClassName)));

            var diagnostics = new BehaviorDiagnostics();
            var context = new BehaviorDecodeContext(pack, new BoneNameMap(boneNames, diagnostics), diagnostics, registry);
            var kind = KindsByRootClass[root.ClassName];
            IBehaviorDocument document = kind switch
            {
                HavokBehaviorFileKind.Project => ProjectDataReader.Read(root, file, context),
                HavokBehaviorFileKind.Character => CharacterDataReader.Read(root, file, context),
                HavokBehaviorFileKind.Behavior => BehaviorGraphReader.Read(root, file, context),
                _ => throw new InvalidOperationException($"Unhandled behavior file kind {kind}"),
            };
            return new HavokBehaviorConversion(kind, document, diagnostics.Summary());
        }

        /// <summary>The kind of a packfile whose root holds a project, character or behavior graph; null for any other packfile.</summary>
        public static HavokBehaviorFileKind? DetectKind(HavokPackfile pack)
        {
            var root = DocumentRoot(pack);
            return root is null ? null : KindsByRootClass[root.ClassName];
        }

        private static HavokObject? DocumentRoot(HavokPackfile pack)
        {
            var roots = HavokRootLevelContainer.Variants(pack).Where(v => KindsByRootClass.ContainsKey(v.ClassName)).ToList();
            return roots.Count switch
            {
                0 => null,
                1 => roots[0],
                _ => throw new HavokFormatException($"Root container holds {roots.Count} behavior roots: {string.Join(", ", roots.Select(r => r.ClassName))}"),
            };
        }
    }
}
