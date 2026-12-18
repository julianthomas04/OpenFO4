namespace AssetConverter.Havok.Behavior.Decoders
{
    public sealed class BlenderGeneratorDecoder : HkbNodeDecoder<BlenderGeneratorFields>
    {
        private const int ReferencePoseWeightThreshold = 0x88;
        private const int BlendParameter = 0x8C;
        private const int MinCyclicBlendParameter = 0x90;
        private const int MaxCyclicBlendParameter = 0x94;
        private const int IndexOfSyncMasterChild = 0x98;
        private const int Flags = 0x9A;
        private const int SubtractLastChild = 0x9C;
        private const int Children = 0xA0;

        public override string ClassName => "hkbBlenderGenerator";

        protected override BlenderGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            node.Real(ReferencePoseWeightThreshold),
            node.Real(BlendParameter),
            node.Real(MinCyclicBlendParameter),
            node.Real(MaxCyclicBlendParameter),
            node.I16(IndexOfSyncMasterChild),
            BehaviorEnums.Flags(node.U16(Flags), BehaviorEnums.BlenderFlags, "blender flags", context.Diagnostics),
            node.Bool(SubtractLastChild),
            context.NodeRefs(node, Children, "blender children"));
    }

    public sealed class BlenderGeneratorChildDecoder : HkbBindableDecoder<BlenderGeneratorChildFields>
    {
        private const int Generator = 0x30;
        private const int BoneWeights = 0x38;
        private const int Weight = 0x40;
        private const int WorldFromModelWeight = 0x44;

        public override string ClassName => "hkbBlenderGeneratorChild";

        protected override BlenderGeneratorChildFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            context.NodeRef(node, Generator, "blender child generator"),
            context.NodeRef(node, BoneWeights, "blender child bone weights"),
            node.Real(Weight),
            node.Real(WorldFromModelWeight));
    }

    /// <summary>Fallout 4's hkbManualSelectorGenerator is 0xD0 bytes: it ends before the endOfClipEventId later Havok versions add.</summary>
    public sealed class ManualSelectorGeneratorDecoder : HkbNodeDecoder<ManualSelectorGeneratorFields>
    {
        private const int Generators = 0x88;
        private const int SelectedGeneratorIndex = 0x98;
        private const int IndexSelector = 0xA0;
        private const int SelectedIndexCanChangeAfterActivate = 0xA8;
        private const int GeneratorChangedTransitionEffect = 0xB0;

        public override string ClassName => "hkbManualSelectorGenerator";

        protected override ManualSelectorGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            context.NodeRefs(node, Generators, "selector generators"),
            node.I16(SelectedGeneratorIndex),
            context.NodeRef(node, IndexSelector, "selector index selector"),
            node.Bool(SelectedIndexCanChangeAfterActivate),
            context.NodeRef(node, GeneratorChangedTransitionEffect, "selector transition effect"));
    }

    public sealed class ModifierGeneratorDecoder : HkbNodeDecoder<ModifierGeneratorFields>
    {
        private const int Modifier = 0x88;
        private const int Generator = 0x90;

        public override string ClassName => "hkbModifierGenerator";

        protected override ModifierGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            context.NodeRef(node, Modifier, "modifier generator modifier"),
            context.NodeRef(node, Generator, "modifier generator generator"));
    }

    /// <summary>
    /// Fallout 4 class, layout from observation: a generator wrapper whose only set member is the wrapped clip generator at 0x90
    /// (every other byte past hkbGenerator is zero in all installed files).
    /// </summary>
    public sealed class DynamicAnimationTaggingGeneratorDecoder : HkbNodeDecoder<DynamicAnimationTaggingGeneratorFields>
    {
        private const int Generator = 0x90;

        public override string ClassName => "DynamicAnimationTaggingGenerator";

        protected override DynamicAnimationTaggingGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) =>
            new(context.NodeRef(node, Generator, "tagging generator child"));
    }

    public sealed class BehaviorReferenceGeneratorDecoder : HkbNodeDecoder<BehaviorReferenceGeneratorFields>
    {
        private const int BehaviorName = 0x88;

        public override string ClassName => "hkbBehaviorReferenceGenerator";

        protected override BehaviorReferenceGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) =>
            new(node.StringAt(BehaviorName));
    }

    /// <summary>The skeleton pointer is a runtime member; nothing else is serialized.</summary>
    public sealed class ReferencePoseGeneratorDecoder : HkbNodeDecoder<ReferencePoseGeneratorFields>
    {
        public override string ClassName => "hkbReferencePoseGenerator";

        protected override ReferencePoseGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new();
    }
}
