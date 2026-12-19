namespace AssetConverter.Havok.Behavior.Decoders
{
    public sealed class StateMachineDecoder : HkbNodeDecoder<StateMachineFields>
    {
        private const int EventToSendWhenStateOrTransitionChanges = 0x88;
        private const int StartStateIdSelector = 0xA0;
        private const int StartStateId = 0xA8;
        private const int ReturnToPreviousStateEventId = 0xAC;
        private const int RandomTransitionEventId = 0xB0;
        private const int TransitionToNextHigherStateEventId = 0xB4;
        private const int TransitionToNextLowerStateEventId = 0xB8;
        private const int SyncVariableIndex = 0xBC;
        private const int WrapAroundStateId = 0xC4;
        private const int MaxSimultaneousTransitions = 0xC5;
        private const int StartStateMode = 0xC6;
        private const int SelfTransitionMode = 0xC7;
        private const int States = 0xD0;
        private const int WildcardTransitions = 0xE0;

        public override string ClassName => "hkbStateMachine";

        protected override StateMachineFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            BehaviorStructs.ReadEvent(node.Struct(EventToSendWhenStateOrTransitionChanges), context, "state machine change event"),
            context.NodeRef(node, StartStateIdSelector, "state machine start state selector"),
            node.I32(StartStateId),
            node.I32(ReturnToPreviousStateEventId),
            node.I32(RandomTransitionEventId),
            node.I32(TransitionToNextHigherStateEventId),
            node.I32(TransitionToNextLowerStateEventId),
            node.I32(SyncVariableIndex),
            node.Bool(WrapAroundStateId),
            node.I8(MaxSimultaneousTransitions),
            BehaviorEnums.Name(node.I8(StartStateMode), BehaviorEnums.StartStateModes, "state machine start state mode"),
            BehaviorEnums.Name(node.I8(SelfTransitionMode), BehaviorEnums.StateMachineSelfTransitionModes, "state machine self transition mode"),
            context.NodeRefs(node, States, "state machine states"),
            BehaviorStructs.ReadTransitions(node, WildcardTransitions, context, "state machine wildcard transitions"));
    }

    public sealed class StateMachineStateInfoDecoder : HkbBindableDecoder<StateMachineStateInfoFields>
    {
        private const int Listeners = 0x30;
        private const int EnterNotifyEvents = 0x40;
        private const int ExitNotifyEvents = 0x48;
        private const int Transitions = 0x50;
        private const int Generator = 0x58;
        private const int Name = 0x60;
        private const int StateId = 0x68;
        private const int Probability = 0x6C;
        private const int Enable = 0x70;

        public override string ClassName => "hkbStateMachineStateInfo";

        public override string? ReadName(HavokObjectReader node) => node.StringAt(Name);

        protected override StateMachineStateInfoFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            context.NodeRefs(node, Listeners, "state listeners"),
            BehaviorStructs.ReadEventPropertyArray(node, EnterNotifyEvents, context, "state enter events"),
            BehaviorStructs.ReadEventPropertyArray(node, ExitNotifyEvents, context, "state exit events"),
            BehaviorStructs.ReadTransitions(node, Transitions, context, "state transitions"),
            context.NodeRef(node, Generator, "state generator"),
            node.I32(StateId),
            node.Real(Probability),
            node.Bool(Enable));
    }
}
