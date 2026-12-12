namespace AssetConverter.Havok.Behavior.Decoders
{
    // Modifiers that refine the pose procedurally. Their parameters are decoded; the runtime state members they carry are not.

    public sealed class DampingModifierDecoder : HkbNodeDecoder<DampingModifierFields>
    {
        private const int KP = 0x58;
        private const int KI = 0x5C;
        private const int KD = 0x60;
        private const int EnableScalarDamping = 0x64;
        private const int EnableVectorDamping = 0x65;
        private const int RawValue = 0x68;
        private const int RawVector = 0x70;

        public override string ClassName => "hkbDampingModifier";

        protected override DampingModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            node.Real(KP), node.Real(KI), node.Real(KD),
            node.Bool(EnableScalarDamping), node.Bool(EnableVectorDamping),
            node.Real(RawValue), node.Vector4(RawVector));
    }

    public sealed class JigglerModifierDecoder : HkbNodeDecoder<JigglerModifierFields>
    {
        private const int JigglerGroups = 0x58;
        private const int JiggleCoordinates = 0x68;

        public override string ClassName => "hkbJigglerModifier";

        protected override JigglerModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            context.NodeRefs(node, JigglerGroups, "jiggler groups"),
            BehaviorEnums.Name(node.I8(JiggleCoordinates), BehaviorEnums.JiggleCoordinates, "jiggle coordinates"));
    }

    /// <summary>A bindable, not a node: one set of bones that jiggle together.</summary>
    public sealed class JigglerGroupDecoder : HkbBindableDecoder<JigglerGroupFields>
    {
        private const int BoneIndices = 0x30;
        private const int Mass = 0x38;
        private const int Stiffness = 0x3C;
        private const int Damping = 0x40;
        private const int MaxElongation = 0x44;
        private const int MaxCompression = 0x48;
        private const int PropagateToChildren = 0x4C;
        private const int AffectSiblings = 0x4D;
        private const int RotateBonesForSkinning = 0x4E;

        public override string ClassName => "hkbJigglerGroup";

        protected override JigglerGroupFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            context.NodeRef(node, BoneIndices, "jiggler group bones"),
            node.Real(Mass), node.Real(Stiffness), node.Real(Damping), node.Real(MaxElongation), node.Real(MaxCompression),
            node.Bool(PropagateToChildren), node.Bool(AffectSiblings), node.Bool(RotateBonesForSkinning));
    }
}
