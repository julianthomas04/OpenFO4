namespace AssetConverter.Havok.Behavior.Decoders
{
    /// <summary>Member offsets and readers shared by the bone array nodes and the character file's bone array variants.</summary>
    public static class BoneArrayLayout
    {
        public const string WeightArrayClass = "hkbBoneWeightArray";
        public const string IndexArrayClass = "hkbBoneIndexArray";

        private const int BoneWeights = 0x30;
        private const int BoneIndices = 0x30;

        public static IReadOnlyDictionary<string, float> ReadWeights(HavokObjectReader array, BoneNameMap bones, string what)
        {
            ArgumentNullException.ThrowIfNull(bones);
            return bones.Weights(array.RealArray(BoneWeights, what), what);
        }

        public static IReadOnlyList<string> ReadBones(HavokObjectReader array, BoneNameMap bones, string what)
        {
            ArgumentNullException.ThrowIfNull(bones);
            return bones.Names(array.I16Array(BoneIndices, what), what);
        }
    }

    public sealed class BoneWeightArrayDecoder : HkbBindableDecoder<BoneWeightArrayFields>
    {
        public override string ClassName => BoneArrayLayout.WeightArrayClass;

        protected override BoneWeightArrayFields Decode(HavokObjectReader node, BehaviorDecodeContext context) =>
            new(BoneArrayLayout.ReadWeights(node, context.Bones, "bone weights"));
    }

    public sealed class BoneIndexArrayDecoder : HkbBindableDecoder<BoneIndexArrayFields>
    {
        public override string ClassName => BoneArrayLayout.IndexArrayClass;

        protected override BoneIndexArrayFields Decode(HavokObjectReader node, BehaviorDecodeContext context) =>
            new(BoneArrayLayout.ReadBones(node, context.Bones, "bone indices"));
    }
}
