namespace AssetConverter.Havok.Behavior.Decoders
{
    public sealed class BlendingTransitionEffectDecoder : HkbNodeDecoder<BlendingTransitionEffectFields>
    {
        private const int SelfTransitionMode = 0x88;
        private const int EventMode = 0x89;
        private const int Duration = 0xA8;
        private const int ToGeneratorStartTimeFraction = 0xAC;
        private const int Flags = 0xB0;
        private const int EndMode = 0xB2;
        private const int BlendCurve = 0xB3;
        private const int AlignmentBone = 0xB4;

        public override string ClassName => "hkbBlendingTransitionEffect";

        protected override BlendingTransitionEffectFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            BehaviorEnums.Name(node.I8(SelfTransitionMode), BehaviorEnums.TransitionEffectSelfTransitionModes, "transition self transition mode"),
            BehaviorEnums.Name(node.I8(EventMode), BehaviorEnums.TransitionEffectEventModes, "transition event mode"),
            node.Real(Duration),
            node.Real(ToGeneratorStartTimeFraction),
            BehaviorEnums.Flags(node.U16(Flags), BehaviorEnums.BlendingTransitionFlags, "blending transition flags", context.Diagnostics),
            BehaviorEnums.Name(node.I8(EndMode), BehaviorEnums.BlendingEndModes, "blending transition end mode"),
            BehaviorEnums.Name(node.I8(BlendCurve), BehaviorEnums.BlendCurves, "blending transition blend curve"),
            context.Bones.Name(node.I16(AlignmentBone), "blending transition alignment bone"));
    }

    /// <summary>An hkbCondition, not an hkbNode: no name, no bindings.</summary>
    public sealed class ExpressionConditionDecoder : IBehaviorClassDecoder
    {
        private const int Expression = 0x10;

        public string ClassName => "hkbExpressionCondition";

        public bool IsBindable => false;

        public string? ReadName(HavokObjectReader node) => null;

        public object DecodeFields(HavokObjectReader node, BehaviorDecodeContext context) =>
            new ExpressionConditionFields(node.StringAt(Expression) ?? throw new HavokFormatException("Expression condition without an expression"));
    }
}
