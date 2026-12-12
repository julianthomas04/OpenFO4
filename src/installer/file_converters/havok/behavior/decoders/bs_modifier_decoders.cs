namespace AssetConverter.Havok.Behavior.Decoders
{
    // Bethesda modifier classes. No public layout reference covers them: offsets come from observing the installed files
    // (object sizes, fixup positions, value patterns) and member names from the member paths of their variable bindings
    // where a binding names them.

    /// <summary>Five (bIsActiveN, bInvertActiveN) bool pairs from 0x58; bIsActiveN are outputs, only bInvertActiveN are ever set.</summary>
    public sealed class IsActiveModifierDecoder : HkbNodeDecoder<IsActiveModifierFields>
    {
        private const int FirstPair = 0x58;

        public override string ClassName => "BSIsActiveModifier";

        protected override IsActiveModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            IsActive(node, 0), InvertActive(node, 0),
            IsActive(node, 1), InvertActive(node, 1),
            IsActive(node, 2), InvertActive(node, 2),
            IsActive(node, 3), InvertActive(node, 3),
            IsActive(node, 4), InvertActive(node, 4));

        private static bool IsActive(HavokObjectReader node, int pair) => node.Bool(FirstPair + 2 * pair);

        private static bool InvertActive(HavokObjectReader node, int pair) => node.Bool(FirstPair + 2 * pair + 1);
    }

    public sealed class TimerModifierDecoder : HkbNodeDecoder<TimerModifierFields>
    {
        private const int AlarmTimeSeconds = 0x58;
        private const int AlarmEvent = 0x60;
        private const int ResetAlarm = 0x70;

        public override string ClassName => "BSTimerModifier";

        protected override TimerModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            node.Real(AlarmTimeSeconds),
            BehaviorStructs.ReadEvent(node.Struct(AlarmEvent), context, "timer alarm event"),
            node.Bool(ResetAlarm));
    }

    public sealed class EventOnDeactivateModifierDecoder : HkbNodeDecoder<EventOnDeactivateModifierFields>
    {
        private const int Event = 0x58;

        public override string ClassName => "BSEventOnDeactivateModifier";

        protected override EventOnDeactivateModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node), BehaviorStructs.ReadEvent(node.Struct(Event), context, "deactivate event"));
    }

    /// <summary>
    /// Three slots of (bEnableEventN, bVariableToTestN, EventToSendN) from 0x58, 0x18 bytes apart: the bools in the first two bytes
    /// and the event at +8.
    /// </summary>
    public sealed class EventOnFalseToTrueModifierDecoder : HkbNodeDecoder<EventOnFalseToTrueModifierFields>
    {
        private const int FirstSlot = 0x58;
        private const int SlotStride = 0x18;
        private const int SlotEnableEvent = 0x00;
        private const int SlotVariableToTest = 0x01;
        private const int SlotEventToSend = 0x08;

        public override string ClassName => "BSEventOnFalseToTrueModifier";

        protected override EventOnFalseToTrueModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            EnableEvent(node, 0), VariableToTest(node, 0), EventToSend(node, 0, context),
            EnableEvent(node, 1), VariableToTest(node, 1), EventToSend(node, 1, context),
            EnableEvent(node, 2), VariableToTest(node, 2), EventToSend(node, 2, context));

        private static bool EnableEvent(HavokObjectReader node, int slot) => node.Bool(FirstSlot + slot * SlotStride + SlotEnableEvent);

        private static bool VariableToTest(HavokObjectReader node, int slot) => node.Bool(FirstSlot + slot * SlotStride + SlotVariableToTest);

        private static BehaviorEvent? EventToSend(HavokObjectReader node, int slot, BehaviorDecodeContext context) =>
            BehaviorStructs.ReadEvent(node.Struct(FirstSlot + slot * SlotStride + SlotEventToSend), context, $"event to send {slot + 1}");
    }

    public sealed class InterpValueModifierDecoder : HkbNodeDecoder<InterpValueModifierFields>
    {
        private const int Source = 0x58;
        private const int Target = 0x5C;
        private const int Result = 0x60;
        private const int Gain = 0x64;

        public override string ClassName => "BSInterpValueModifier";

        protected override InterpValueModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node), node.Real(Source), node.Real(Target), node.Real(Result), node.Real(Gain));
    }

    /// <summary>Two modifier pointers; the one at 0x70 is the one that undoes the first.</summary>
    public sealed class ModifyOnceModifierDecoder : HkbNodeDecoder<ModifyOnceModifierFields>
    {
        private const int OnActivateModifier = 0x60;
        private const int OnDeactivateModifier = 0x70;

        public override string ClassName => "BSModifyOnceModifier";

        protected override ModifyOnceModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            context.NodeRef(node, OnActivateModifier, "modify once activate modifier"),
            context.NodeRef(node, OnDeactivateModifier, "modify once deactivate modifier"));
    }

    public sealed class EventEveryNEventsModifierDecoder : HkbNodeDecoder<EventEveryNEventsModifierFields>
    {
        private const int EventToCheckFor = 0x58;
        private const int EventToSend = 0x68;
        private const int NumberOfEventsBeforeSend = 0x78;
        private const int MinimumNumberOfEventsBeforeSend = 0x79;
        private const int RandomizeNumberOfEvents = 0x7A;

        public override string ClassName => "BSEventEveryNEventsModifier";

        protected override EventEveryNEventsModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            HkbBaseLayout.ModifierEnabled(node),
            BehaviorStructs.ReadEvent(node.Struct(EventToCheckFor), context, "event to check for"),
            BehaviorStructs.ReadEvent(node.Struct(EventToSend), context, "event to send"),
            node.I8(NumberOfEventsBeforeSend),
            node.I8(MinimumNumberOfEventsBeforeSend),
            node.Bool(RandomizeNumberOfEvents));
    }

    /// <summary>
    /// Four (floatVariableN, floatValueN) pairs from 0x58 and four (intVariableN, intValueN) pairs from 0xF8, eight bytes each. The
    /// variable members only carry output bindings; the bytes between the two groups are zero in every installed file and a set
    /// byte there is reported, since its meaning is unknown.
    /// </summary>
    public sealed class AssignVariablesModifierDecoder : HkbNodeDecoder<AssignVariablesModifierFields>
    {
        private const int FirstFloatValue = 0x5C;
        private const int FirstIntValue = 0xFC;
        private const int PairStride = 8;
        private const int UnknownStart = 0x78;
        private const int UnknownEnd = 0xF8;

        public override string ClassName => "BSAssignVariablesModifier";

        protected override AssignVariablesModifierFields Decode(HavokObjectReader node, BehaviorDecodeContext context)
        {
            if (node.AnyNonZero(UnknownStart, UnknownEnd))
                context.Diagnostics.Warn($"{ClassName}: unrecognized data between its float and int slots ignored");
            return new AssignVariablesModifierFields(
                HkbBaseLayout.ModifierEnabled(node),
                node.Real(FirstFloatValue), node.Real(FirstFloatValue + PairStride),
                node.Real(FirstFloatValue + 2 * PairStride), node.Real(FirstFloatValue + 3 * PairStride),
                node.I32(FirstIntValue), node.I32(FirstIntValue + PairStride),
                node.I32(FirstIntValue + 2 * PairStride), node.I32(FirstIntValue + 3 * PairStride));
        }
    }
}
