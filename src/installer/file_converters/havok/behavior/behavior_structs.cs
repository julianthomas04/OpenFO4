namespace AssetConverter.Havok.Behavior
{
    /// <summary>Inline Havok structs and helper objects several decoders share: bindings, events, transitions.</summary>
    public static class BehaviorStructs
    {
        private const string BindingSetClass = "hkbVariableBindingSet";
        private const string StringPayloadClass = "hkbStringEventPayload";
        private const string TransitionArrayClass = "hkbStateMachineTransitionInfoArray";
        private const string EventPropertyArrayClass = "hkbStateMachineEventPropertyArray";

        // hkbVariableBindingSet
        private const int BindingSetBindings = 0x10;
        // hkbVariableBindingSet::Binding
        private const int BindingSize = 0x28;
        private const int BindingMemberPath = 0x00;
        private const int BindingVariableIndex = 0x1C;
        private const int BindingBitIndex = 0x20;
        private const int BindingType = 0x21;
        // hkbEventBase / hkbEventProperty
        private const int EventId = 0x00;
        private const int EventPayload = 0x08;
        private const int EventPropertySize = 0x10;
        // hkbStringEventPayload
        private const int StringPayloadData = 0x10;
        // hkbStateMachineEventPropertyArray, hkbStateMachineTransitionInfoArray
        private const int EventPropertyArrayEvents = 0x10;
        private const int TransitionArrayTransitions = 0x10;
        // hkbStateMachine::TransitionInfo
        private const int TransitionSize = 0x48;
        private const int TransitionTriggerInterval = 0x00;
        private const int TransitionInitiateInterval = 0x10;
        private const int TransitionEffect = 0x20;
        private const int TransitionCondition = 0x28;
        private const int TransitionEventId = 0x30;
        private const int TransitionToStateId = 0x34;
        private const int TransitionFromNestedStateId = 0x38;
        private const int TransitionToNestedStateId = 0x3C;
        private const int TransitionPriority = 0x40;
        private const int TransitionFlags = 0x42;
        // hkbStateMachine::TimeInterval
        private const int IntervalEnterEventId = 0x00;
        private const int IntervalExitEventId = 0x04;
        private const int IntervalEnterTime = 0x08;
        private const int IntervalExitTime = 0x0C;

        private static readonly IReadOnlyList<string> BindingTypes = new[] { "variable", "characterProperty" };

        /// <summary>The bindings of an hkbBindable; empty when it has no binding set.</summary>
        public static IReadOnlyList<BehaviorBinding> ReadBindings(HavokObjectReader bindable, BehaviorDecodeContext context, string what)
        {
            ArgumentNullException.ThrowIfNull(context);
            var set = context.Inline(bindable, HkbBaseLayout.VariableBindingSet, BindingSetClass, $"{what} bindings");
            if (set is null) return Array.Empty<BehaviorBinding>();

            return set.Value.StructArray(BindingSetBindings, BindingSize, $"{what} bindings")
                .Select(binding => new BehaviorBinding(
                    binding.StringAt(BindingMemberPath) ?? throw new HavokFormatException($"{what}: binding without a member path"),
                    binding.I32(BindingVariableIndex),
                    binding.I8(BindingBitIndex),
                    BehaviorEnums.Name(binding.I8(BindingType), BindingTypes, $"{what} binding type")))
                .ToList();
        }

        /// <summary>An hkbEvent / hkbEventProperty struct; null when it names no event and carries no payload.</summary>
        public static BehaviorEvent? ReadEvent(HavokObjectReader evt, BehaviorDecodeContext context, string what)
        {
            ArgumentNullException.ThrowIfNull(context);
            int id = evt.I32(EventId);
            string? payload = ReadPayload(evt, context, what);
            return id == -1 && payload is null ? null : new BehaviorEvent(id, payload);
        }

        /// <summary>The events of an hkbStateMachineEventPropertyArray the pointer at <paramref name="field"/> names; empty for null.</summary>
        public static IReadOnlyList<BehaviorEvent> ReadEventPropertyArray(HavokObjectReader owner, int field, BehaviorDecodeContext context, string what)
        {
            ArgumentNullException.ThrowIfNull(context);
            var array = context.Inline(owner, field, EventPropertyArrayClass, what);
            if (array is null) return Array.Empty<BehaviorEvent>();

            return array.Value.StructArray(EventPropertyArrayEvents, EventPropertySize, what)
                .Select(evt => ReadEvent(evt, context, what) ?? new BehaviorEvent(-1, null))
                .ToList();
        }

        /// <summary>The transitions of an hkbStateMachineTransitionInfoArray the pointer at <paramref name="field"/> names; empty for null.</summary>
        public static IReadOnlyList<BehaviorTransition> ReadTransitions(HavokObjectReader owner, int field, BehaviorDecodeContext context, string what)
        {
            ArgumentNullException.ThrowIfNull(context);
            var array = context.Inline(owner, field, TransitionArrayClass, what);
            if (array is null) return Array.Empty<BehaviorTransition>();

            return array.Value.StructArray(TransitionArrayTransitions, TransitionSize, what)
                .Select(transition => ReadTransition(transition, context, what))
                .ToList();
        }

        private static BehaviorTransition ReadTransition(HavokObjectReader transition, BehaviorDecodeContext context, string what)
        {
            int flags = transition.U16(TransitionFlags);
            return new BehaviorTransition(
                (flags & BehaviorEnums.TransitionFlagUseTriggerInterval) != 0 ? ReadInterval(transition.Struct(TransitionTriggerInterval)) : null,
                (flags & BehaviorEnums.TransitionFlagUseInitiateInterval) != 0 ? ReadInterval(transition.Struct(TransitionInitiateInterval)) : null,
                context.NodeRef(transition, TransitionEffect, $"{what} transition effect"),
                context.NodeRef(transition, TransitionCondition, $"{what} condition"),
                transition.I32(TransitionEventId),
                transition.I32(TransitionToStateId),
                transition.I32(TransitionFromNestedStateId),
                transition.I32(TransitionToNestedStateId),
                transition.I16(TransitionPriority),
                BehaviorEnums.Flags((uint)flags, BehaviorEnums.TransitionFlags, $"{what} transition flags", context.Diagnostics));
        }

        private static BehaviorTimeInterval ReadInterval(HavokObjectReader interval) => new(
            interval.I32(IntervalEnterEventId), interval.I32(IntervalExitEventId), interval.Real(IntervalEnterTime), interval.Real(IntervalExitTime));

        /// <summary>The text of an hkbStringEventPayload; another payload class is reported and dropped, the event itself is kept.</summary>
        private static string? ReadPayload(HavokObjectReader evt, BehaviorDecodeContext context, string what)
        {
            int? target = evt.PointerAt(EventPayload);
            if (target is null) return null;

            var payload = context.Pack.RequireObjectAt(target.Value, $"{what} payload");
            if (payload.ClassName != StringPayloadClass)
            {
                context.Diagnostics.Unsupported(payload.ClassName);
                return null;
            }
            return context.Reader(payload).StringAt(StringPayloadData) ?? "";
        }
    }
}
