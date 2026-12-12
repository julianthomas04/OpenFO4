namespace AssetConverter.Havok.Behavior.Decoders
{
    // Bethesda generator classes. No public layout reference covers them: offsets come from observing the installed files (object
    // sizes, fixup positions, value patterns) and member names from the member paths of their variable bindings where one names them.

    /// <summary>The 24 bytes past hkbGenerator are zero in every installed file.</summary>
    public sealed class BehaviorGraphSwapGeneratorDecoder : HkbNodeDecoder<BehaviorGraphSwapGeneratorFields>
    {
        private const int MembersStart = 0x88;
        private const int MembersEnd = 0xA0;

        public override string ClassName => "BSBehaviorGraphSwapGenerator";

        protected override BehaviorGraphSwapGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context)
        {
            if (node.AnyNonZero(MembersStart, MembersEnd))
                context.Diagnostics.Warn($"{ClassName}: unrecognized member data ignored");
            return new BehaviorGraphSwapGeneratorFields();
        }
    }

    /// <summary>The default generator at 0x90 and an array of bone data pointers at 0x98; the 8 bytes at 0x88 are zero in every installed file.</summary>
    public sealed class BoneSwitchGeneratorDecoder : HkbNodeDecoder<BoneSwitchGeneratorFields>
    {
        private const int Unknown = 0x88;
        private const int DefaultGenerator = 0x90;
        private const int Children = 0x98;

        public override string ClassName => "BSBoneSwitchGenerator";

        protected override BoneSwitchGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context)
        {
            if (node.AnyNonZero(Unknown, DefaultGenerator))
                context.Diagnostics.Warn($"{ClassName}: unrecognized member data ignored");
            return new BoneSwitchGeneratorFields(
                context.NodeRef(node, DefaultGenerator, "bone switch default generator"),
                context.NodeRefs(node, Children, "bone switch children"));
        }
    }

    /// <summary>A bindable (not a node): a generator and the bone weights that select where it applies.</summary>
    public sealed class BoneSwitchGeneratorBoneDataDecoder : HkbBindableDecoder<BoneSwitchGeneratorBoneDataFields>
    {
        private const int Generator = 0x30;
        private const int BoneWeights = 0x38;

        public override string ClassName => "BSBoneSwitchGeneratorBoneData";

        protected override BoneSwitchGeneratorBoneDataFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            context.NodeRef(node, Generator, "bone data generator"),
            context.NodeRef(node, BoneWeights, "bone data bone weights"));
    }

    public sealed class StateTaggingGeneratorDecoder : HkbNodeDecoder<StateTaggingGeneratorFields>
    {
        private const int DefaultGenerator = 0x90;
        private const int StateToSetAs = 0x98;
        private const int PriorityToSetAs = 0x9C;

        public override string ClassName => "BSiStateTaggingGenerator";

        protected override StateTaggingGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            context.NodeRef(node, DefaultGenerator, "state tagging child"),
            node.I32(StateToSetAs),
            node.I32(PriorityToSetAs));
    }

    /// <summary>The byte at 0x98 is 1 exactly where fTimePercent is bound; the float at 0x94 is fPercent (initial 1).</summary>
    public sealed class GamebryoSequenceGeneratorDecoder : HkbNodeDecoder<GamebryoSequenceGeneratorFields>
    {
        private const int SequenceName = 0x88;
        private const int BlendModeFunction = 0x90;
        private const int Percent = 0x94;
        private const int UsesTimePercent = 0x98;

        public override string ClassName => "BGSGamebryoSequenceGenerator";

        protected override GamebryoSequenceGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            node.StringAt(SequenceName), node.I32(BlendModeFunction), node.Real(Percent), node.Bool(UsesTimePercent));
    }
}
