using AssetConverter.Havok.Behavior.Decoders;

namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// hkbCharacterData with its hkbCharacterStringData, hkbVariableValueSet and hkbMirroredSkeletonInfo. The IK and AI driver infos are
    /// not converted; they are reported as unsupported.
    /// </summary>
    public static class CharacterDataReader
    {
        public const string CharacterClass = "hkbCharacterData";
        private const string StringDataClass = "hkbCharacterStringData";
        private const string ValueSetClass = "hkbVariableValueSet";
        private const string MirroringClass = "hkbMirroredSkeletonInfo";

        // hkbCharacterData
        private const int CharacterPropertyInfos = 0x70;
        private const int CharacterPropertyValues = 0x90;
        private const int FootIkDriverInfo = 0x98;
        private const int HandIkDriverInfo = 0xA0;
        private const int AiControlDriverInfo = 0xA8;
        private const int StringData = 0xB0;
        private const int MirroredSkeletonInfo = 0xB8;
        // hkbCharacterStringData
        private const int AnimationBundleNameData = 0x30;
        private const int CharacterPropertyNames = 0x50;
        private const int Name = 0xA0;
        private const int RigName = 0xA8;
        private const int BehaviorFilename = 0xB8;
        // hkbAssetBundleStringData
        private const int BundleSize = 0x18;
        private const int BundleAssetNames = 0x08;
        // hkbMirroredSkeletonInfo
        private const int MirrorAxis = 0x10;
        private const int BonePairMap = 0x20;

        public static CharacterFileDocument Read(HavokObject characterObject, string file, BehaviorDecodeContext context)
        {
            ArgumentNullException.ThrowIfNull(characterObject);
            ArgumentNullException.ThrowIfNull(context);
            var character = context.Reader(characterObject);
            var strings = context.RequireInline(character, StringData, StringDataClass, "character string data");
            var values = context.Inline(character, CharacterPropertyValues, ValueSetClass, "character property values");
            ReportUnconverted(character, context, FootIkDriverInfo, HandIkDriverInfo, AiControlDriverInfo);

            var arrays = new VariantArrays(context);
            var variables = BehaviorVariableReader.Read(
                strings.StringArray(CharacterPropertyNames, "character property names"),
                BehaviorVariableReader.ReadTypes(character, CharacterPropertyInfos, "character property infos"),
                values,
                arrays.Convert,
                "character properties");

            return new CharacterFileDocument(
                BehaviorJson.SchemaVersion, file,
                strings.StringAt(Name), strings.StringAt(RigName), strings.StringAt(BehaviorFilename),
                variables,
                arrays.Weights.OrderBy(a => a.Id).ToList(),
                arrays.Indices.OrderBy(a => a.Id).ToList(),
                ReadMirroring(character, context),
                strings.StructArray(AnimationBundleNameData, BundleSize, "animation bundles")
                    .SelectMany(bundle => bundle.StringArray(BundleAssetNames, "animation bundle assets"))
                    .ToList());
        }

        private static CharacterMirroring? ReadMirroring(HavokObjectReader character, BehaviorDecodeContext context)
        {
            var mirroring = context.Inline(character, MirroredSkeletonInfo, MirroringClass, "mirrored skeleton info");
            if (mirroring is null) return null;
            var info = mirroring.Value;
            return new CharacterMirroring(
                info.Vector4(MirrorAxis),
                context.Bones.Pairs(info.I16Array(BonePairMap, "bone pair map"), "mirrored bone pairs"));
        }

        private static void ReportUnconverted(HavokObjectReader character, BehaviorDecodeContext context, params int[] fields)
        {
            foreach (int field in fields)
            {
                int? target = character.PointerAt(field);
                if (target is not null)
                    context.Diagnostics.Unsupported(context.Pack.RequireObjectAt(target.Value, "character driver info").ClassName);
            }
        }

        /// <summary>
        /// Converts each variant a pointer property names once: a bone weight or bone index array becomes a file-level entry whose id is
        /// its variant index; any other class is reported and the property's initial value is null.
        /// </summary>
        private sealed class VariantArrays
        {
            private readonly BehaviorDecodeContext _context;
            private readonly Dictionary<int, object?> _converted = new();

            public VariantArrays(BehaviorDecodeContext context) => _context = context;

            public List<CharacterBoneWeightArray> Weights { get; } = new();

            public List<CharacterBoneIndexArray> Indices { get; } = new();

            public object? Convert(int index, int? target)
            {
                if (target is null) return null;
                if (!_converted.TryGetValue(index, out object? id))
                {
                    id = ConvertNew(index, target.Value);
                    _converted.Add(index, id);
                }
                return id;
            }

            private int? ConvertNew(int index, int target)
            {
                var variant = _context.Pack.RequireObjectAt(target, "character property value");
                var reader = _context.Reader(variant);
                switch (variant.ClassName)
                {
                    case BoneArrayLayout.WeightArrayClass:
                        Weights.Add(new CharacterBoneWeightArray(index, BoneArrayLayout.ReadWeights(reader, _context.Bones, "character bone weights")));
                        return index;
                    case BoneArrayLayout.IndexArrayClass:
                        Indices.Add(new CharacterBoneIndexArray(index, BoneArrayLayout.ReadBones(reader, _context.Bones, "character bone indices")));
                        return index;
                    default:
                        _context.Diagnostics.Unsupported(variant.ClassName);
                        return null;
                }
            }
        }
    }
}
