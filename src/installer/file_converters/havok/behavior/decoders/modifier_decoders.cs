namespace AssetConverter.Havok.Behavior.Decoders
{
    public sealed class ModifierListDecoder : HkbNodeDecoder<ModifierListFields>
    {
        private const int Modifiers = 0x58;

        public override string ClassName => "hkbModifierList";

        protected override ModifierListFields Decode(HavokObjectReader node, BehaviorDecodeContext context) =>
            new(HkbBaseLayout.ModifierEnabled(node), context.NodeRefs(node, Modifiers, "modifier list modifiers"));
    }

    public sealed class EventDrivenModifierDecoder : HkbNodeDecoder<EventDrivenModifierFields>
    {
        private const int Modifier = 0x58;
        private const int ActivateEventId = 0x60;
        private const int DeactivateEventId = 0x64;
        private const int ActiveByDefault = 0x68;

        public override string ClassName => "hkbEventDrivenModifier";

        protected override EventDrivenModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            context.NodeRef(node, Modifier, "event driven modifier child"),
            node.I32(ActivateEventId),
            node.I32(DeactivateEventId),
            node.Bool(ActiveByDefault));
    }

    public sealed class EventsFromRangeModifierDecoder : HkbNodeDecoder<EventsFromRangeModifierFields>
    {
        private const string RangeArrayClass = "hkbEventRangeDataArray";

        private const int InputValue = 0x58;
        private const int LowerBound = 0x5C;
        private const int EventRanges = 0x60;

        // hkbEventRangeDataArray, hkbEventRangeData
        private const int RangeArrayEventData = 0x10;
        private const int RangeSize = 0x20;
        private const int RangeUpperBound = 0x00;
        private const int RangeEvent = 0x08;
        private const int RangeEventMode = 0x18;

        public override string ClassName => "hkbEventsFromRangeModifier";

        protected override EventsFromRangeModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node), node.Real(InputValue), node.Real(LowerBound), ReadRanges(node, context));

        private static List<EventRange> ReadRanges(HavokObjectReader node, BehaviorDecodeContext context)
        {
            var array = context.Inline(node, EventRanges, RangeArrayClass, "event ranges");
            if (array is null) return new List<EventRange>();

            return array.Value.StructArray(RangeArrayEventData, RangeSize, "event ranges")
                .Select(range => new EventRange(
                    range.Real(RangeUpperBound),
                    BehaviorStructs.ReadEvent(range.Struct(RangeEvent), context, "event range event"),
                    BehaviorEnums.Name(range.I8(RangeEventMode), BehaviorEnums.EventRangeModes, "event range mode")))
                .ToList();
        }
    }

    /// <summary>The compiled expression set and the internal per-expression state are runtime members and are not converted.</summary>
    public sealed class EvaluateExpressionModifierDecoder : HkbNodeDecoder<EvaluateExpressionModifierFields>
    {
        private const string ExpressionArrayClass = "hkbExpressionDataArray";

        private const int Expressions = 0x58;

        // hkbExpressionDataArray, hkbExpressionData
        private const int ArrayExpressionsData = 0x10;
        private const int ExpressionSize = 0x18;
        private const int ExpressionText = 0x00;
        private const int ExpressionAssignmentVariableIndex = 0x08;
        private const int ExpressionAssignmentEventIndex = 0x0C;
        private const int ExpressionEventMode = 0x10;

        public override string ClassName => "hkbEvaluateExpressionModifier";

        protected override EvaluateExpressionModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) =>
            new(HkbBaseLayout.ModifierEnabled(node), ReadExpressions(node, context));

        private static List<ExpressionData> ReadExpressions(HavokObjectReader node, BehaviorDecodeContext context)
        {
            var array = context.Inline(node, Expressions, ExpressionArrayClass, "expressions");
            if (array is null) return new List<ExpressionData>();

            return array.Value.StructArray(ArrayExpressionsData, ExpressionSize, "expressions")
                .Select(data => new ExpressionData(
                    data.StringAt(ExpressionText) ?? throw new HavokFormatException("Expression data without an expression"),
                    data.I32(ExpressionAssignmentVariableIndex),
                    data.I32(ExpressionAssignmentEventIndex),
                    BehaviorEnums.Name(data.I8(ExpressionEventMode), BehaviorEnums.ExpressionEventModes, "expression event mode")))
                .ToList();
        }
    }

    /// <summary>The elapsed-seconds member is runtime state and is not converted.</summary>
    public sealed class HkbTimerModifierDecoder : HkbNodeDecoder<HkbTimerModifierFields>
    {
        private const int AlarmTimeSeconds = 0x58;
        private const int AlarmEvent = 0x60;

        public override string ClassName => "hkbTimerModifier";

        protected override HkbTimerModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            node.Real(AlarmTimeSeconds),
            BehaviorStructs.ReadEvent(node.Struct(AlarmEvent), context, "timer alarm event"));
    }

    /// <summary>The handleOut member is a runtime output and is not converted.</summary>
    public sealed class GetHandleOnBoneModifierDecoder : HkbNodeDecoder<GetHandleOnBoneModifierFields>
    {
        private const int LocalFrameName = 0x60;
        private const int RagdollBoneIndex = 0x68;
        private const int AnimationBoneIndex = 0x6A;

        public override string ClassName => "hkbGetHandleOnBoneModifier";

        protected override GetHandleOnBoneModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            node.StringAt(LocalFrameName),
            node.I16(RagdollBoneIndex),
            context.Bones.Name(node.I16(AnimationBoneIndex), "handle bone"));
    }

    /// <summary>Each hand's targetHandle is a runtime pointer and is not converted.</summary>
    public sealed class HandIkControlsModifierDecoder : HkbNodeDecoder<HandIkControlsModifierFields>
    {
        private const int Hands = 0x58;

        // hkbHandIkControlsModifier::Hand
        private const int HandSize = 0x70;
        private const int HandControlData = 0x00;
        private const int HandIndex = 0x60;
        private const int HandEnable = 0x64;

        // hkbHandIkControlData
        private const int TargetPosition = 0x00;
        private const int TargetRotation = 0x10;
        private const int TargetNormal = 0x20;
        private const int TransformOnFraction = 0x38;
        private const int NormalOnFraction = 0x3C;
        private const int FadeInDuration = 0x40;
        private const int FadeOutDuration = 0x44;
        private const int ExtrapolationTimeStep = 0x48;
        private const int HandleChangeSpeed = 0x4C;
        private const int HandleChangeMode = 0x50;
        private const int FixUp = 0x51;

        public override string ClassName => "hkbHandIkControlsModifier";

        protected override HandIkControlsModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            node.StructArray(Hands, HandSize, "hand IK hands")
                .Select(hand => new HandIkControlsHand(ReadControlData(hand.Struct(HandControlData)), hand.I32(HandIndex), hand.Bool(HandEnable)))
                .ToList());

        private static HandIkControlData ReadControlData(HavokObjectReader data) => new(
            data.Vector4(TargetPosition),
            data.Vector4(TargetRotation),
            data.Vector4(TargetNormal),
            data.Real(TransformOnFraction),
            data.Real(NormalOnFraction),
            data.Real(FadeInDuration),
            data.Real(FadeOutDuration),
            data.Real(ExtrapolationTimeStep),
            data.Real(HandleChangeSpeed),
            BehaviorEnums.Name(data.I8(HandleChangeMode), BehaviorEnums.HandleChangeModes, "hand IK handle change mode"),
            data.Bool(FixUp));
    }
}
