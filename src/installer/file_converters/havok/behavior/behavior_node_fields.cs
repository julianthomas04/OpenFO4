using System.Text.Json.Serialization;

namespace AssetConverter.Havok.Behavior
{
    // The "fields" object of each decoded node class. Members carry the Havok member names; int? members that name generators,
    // modifiers, effects, conditions, selectors or bone arrays are node ids. Enums and flags are camelCase Havok value names.

    public sealed record StateMachineFields(
        BehaviorEvent? EventToSendWhenStateOrTransitionChanges, int? StartStateIdSelector, int StartStateId, int ReturnToPreviousStateEventId,
        int RandomTransitionEventId, int TransitionToNextHigherStateEventId, int TransitionToNextLowerStateEventId, int SyncVariableIndex,
        bool WrapAroundStateId, int MaxSimultaneousTransitions, string StartStateMode, string SelfTransitionMode, IReadOnlyList<int> States,
        IReadOnlyList<BehaviorTransition> WildcardTransitions);

    public sealed record StateMachineStateInfoFields(
        IReadOnlyList<int> Listeners, IReadOnlyList<BehaviorEvent> EnterNotifyEvents, IReadOnlyList<BehaviorEvent> ExitNotifyEvents,
        IReadOnlyList<BehaviorTransition> Transitions, int? Generator, int StateId, float Probability, bool Enable);

    /// <param name="AnimationName">The raw animation file name as authored; resolving it to a clip is the engine's job.</param>
    public sealed record ClipGeneratorFields(
        string? AnimationName, IReadOnlyList<ClipTrigger> Triggers, float CropStartAmountLocalTime, float CropEndAmountLocalTime, float StartTime,
        float PlaybackSpeed, float EnforcedDuration, float UserControlledTimeFraction, string Mode, IReadOnlyList<string> Flags);

    public sealed record ClipTrigger(float LocalTime, BehaviorEvent? Event, bool RelativeToEndOfClip, bool Acyclic, bool IsAnnotation);

    public sealed record BlenderGeneratorFields(
        float ReferencePoseWeightThreshold, float BlendParameter, float MinCyclicBlendParameter, float MaxCyclicBlendParameter,
        int IndexOfSyncMasterChild, IReadOnlyList<string> Flags, bool SubtractLastChild, IReadOnlyList<int> Children);

    public sealed record BlenderGeneratorChildFields(int? Generator, int? BoneWeights, float Weight, float WorldFromModelWeight);

    public sealed record ManualSelectorGeneratorFields(
        IReadOnlyList<int> Generators, int SelectedGeneratorIndex, int? IndexSelector, bool SelectedIndexCanChangeAfterActivate,
        int? GeneratorChangedTransitionEffect);

    public sealed record ModifierGeneratorFields(int? Modifier, int? Generator);

    public sealed record ModifierListFields(bool Enable, IReadOnlyList<int> Modifiers);

    /// <param name="Expression">The condition text, verbatim.</param>
    public sealed record ExpressionConditionFields(string Expression);

    /// <param name="AlignmentBone">Bone name; null for none.</param>
    public sealed record BlendingTransitionEffectFields(
        string SelfTransitionMode, string EventMode, float Duration, float ToGeneratorStartTimeFraction, IReadOnlyList<string> Flags,
        string EndMode, string BlendCurve, string? AlignmentBone);

    public sealed record EventDrivenModifierFields(bool Enable, int? Modifier, int ActivateEventId, int DeactivateEventId, bool ActiveByDefault);

    public sealed record EventsFromRangeModifierFields(bool Enable, float InputValue, float LowerBound, IReadOnlyList<EventRange> EventRanges);

    public sealed record EventRange(float UpperBound, BehaviorEvent? Event, string EventMode);

    /// <param name="Expressions">Evaluated in order, every frame the modifier is active.</param>
    public sealed record EvaluateExpressionModifierFields(bool Enable, IReadOnlyList<ExpressionData> Expressions);

    /// <param name="Expression">The expression text, verbatim.</param>
    /// <param name="AssignmentVariableIndex">Index into the graph's variables that receives the result; -1 for none.</param>
    /// <param name="AssignmentEventIndex">Index into the graph's events that is sent according to the event mode; -1 for none.</param>
    /// <param name="EventMode">sendOnce, sendOnTrue, sendOnFalseToTrue or sendEveryFrameOnceTrue.</param>
    public sealed record ExpressionData(string Expression, int AssignmentVariableIndex, int AssignmentEventIndex, string EventMode);

    public sealed record HkbTimerModifierFields(bool Enable, float AlarmTimeSeconds, BehaviorEvent? AlarmEvent);

    /// <param name="RagdollBoneIndex">Index into the ragdoll skeleton, which the installer does not map; -1 for none.</param>
    /// <param name="AnimationBone">Bone name; null for none.</param>
    public sealed record GetHandleOnBoneModifierFields(bool Enable, string? LocalFrameName, int RagdollBoneIndex, string? AnimationBone);

    public sealed record HandIkControlsModifierFields(bool Enable, IReadOnlyList<HandIkControlsHand> Hands);

    public sealed record HandIkControlsHand(HandIkControlData ControlData, int HandIndex, bool Enable);

    public sealed record HandIkControlData(
        IReadOnlyList<float> TargetPosition, IReadOnlyList<float> TargetRotation, IReadOnlyList<float> TargetNormal, float TransformOnFraction,
        float NormalOnFraction, float FadeInDuration, float FadeOutDuration, float ExtrapolationTimeStep, float HandleChangeSpeed,
        string HandleChangeMode, bool FixUp);

    /// <param name="BoneWeights">Weight per bone name, in skeleton order; bones the array does not reach are absent (weight 0).</param>
    public sealed record BoneWeightArrayFields(IReadOnlyDictionary<string, float> BoneWeights);

    public sealed record BoneIndexArrayFields(IReadOnlyList<string> Bones);

    public sealed record IsActiveModifierFields(
        bool Enable, bool BIsActive0, bool BInvertActive0, bool BIsActive1, bool BInvertActive1, bool BIsActive2, bool BInvertActive2,
        bool BIsActive3, bool BInvertActive3, bool BIsActive4, bool BInvertActive4);

    public sealed record TimerModifierFields(bool Enable, float AlarmTimeSeconds, BehaviorEvent? AlarmEvent, bool ResetAlarm);

    public sealed record EventOnDeactivateModifierFields(bool Enable, BehaviorEvent? Event);

    /// <summary>
    /// Slot n sends eventToSendN when bVariableToTestN goes from false to true while bEnableEventN is set. bVariableToTestN is an
    /// input that is driven through its binding.
    /// </summary>
    public sealed record EventOnFalseToTrueModifierFields(
        bool Enable, bool BEnableEvent1, bool BVariableToTest1, BehaviorEvent? EventToSend1, bool BEnableEvent2, bool BVariableToTest2,
        BehaviorEvent? EventToSend2, bool BEnableEvent3, bool BVariableToTest3, BehaviorEvent? EventToSend3);

    /// <summary>Moves result toward target by gain per step; source, target and result are normally driven through bindings.</summary>
    public sealed record InterpValueModifierFields(bool Enable, float Source, float Target, float Result, float Gain);

    public sealed record ModifyOnceModifierFields(bool Enable, int? OnActivateModifier, int? OnDeactivateModifier);

    public sealed record EventEveryNEventsModifierFields(
        bool Enable, BehaviorEvent? EventToCheckFor, BehaviorEvent? EventToSend, int NumberOfEventsBeforeSend, int MinimumNumberOfEventsBeforeSend,
        bool RandomizeNumberOfEvents);

    /// <summary>
    /// Slot n writes floatValueN / intValueN to whatever the output binding on member floatVariableN / intVariableN names; a slot
    /// without that binding does nothing.
    /// </summary>
    public sealed record AssignVariablesModifierFields(
        bool Enable, float FloatValue1, float FloatValue2, float FloatValue3, float FloatValue4, int IntValue1, int IntValue2, int IntValue3,
        int IntValue4);

    public sealed record DynamicAnimationTaggingGeneratorFields(int? Generator);

    /// <param name="BehaviorName">Raw behavior file name as authored, e.g. "Behaviors\GunBehavior.hkx"; the engine resolves and loads it.</param>
    public sealed record BehaviorReferenceGeneratorFields(string? BehaviorName);

    /// <summary>A generator that outputs the skeleton's reference pose; it has no members.</summary>
    public sealed record ReferencePoseGeneratorFields;

    /// <summary>
    /// Fallout 4's graph swap generator carries no serialized members: the game swaps the graph under it at runtime, so the node only
    /// marks the swap point.
    /// </summary>
    public sealed record BehaviorGraphSwapGeneratorFields;

    public sealed record BoneSwitchGeneratorFields(int? DefaultGenerator, IReadOnlyList<int> Children);

    /// <param name="BoneWeights">Node id of the bone weight array; the node's "spBoneWeight" binding can replace it with a character property.</param>
    public sealed record BoneSwitchGeneratorBoneDataFields(int? Generator, int? BoneWeights);

    public sealed record StateTaggingGeneratorFields(int? DefaultGenerator, int IStateToSetAs, int IPriorityToSetAs);

    /// <param name="BlendModeFunction">0 none, 1 percent, 2 one minus percent.</param>
    /// <param name="FPercent">The Havok member fPercent.</param>
    /// <param name="FTimePercent">The byte at 0x98: set exactly where the Havok member fTimePercent is bound, so it stands for that member.</param>
    public sealed record GamebryoSequenceGeneratorFields(string? SequenceName, int BlendModeFunction, float FPercent, bool FTimePercent);

    /// <summary>
    /// Only the controller inputs: the raw, damped and error members are runtime state and are not converted. The gains carry explicit
    /// names because the camelCase policy would write KP as "kp" instead of the Havok member name "kP".
    /// </summary>
    public sealed record DampingModifierFields(
        bool Enable, [property: JsonPropertyName("kP")] float KP, [property: JsonPropertyName("kI")] float KI,
        [property: JsonPropertyName("kD")] float KD, bool EnableScalarDamping, bool EnableVectorDamping, float RawValue, IReadOnlyList<float> RawVector);

    public sealed record JigglerModifierFields(bool Enable, IReadOnlyList<int> JigglerGroups, string JiggleCoordinates);

    /// <param name="BoneIndices">Node id of the bone index array.</param>
    public sealed record JigglerGroupFields(
        int? BoneIndices, float Mass, float Stiffness, float Damping, float MaxElongation, float MaxCompression, bool PropagateToChildren,
        bool AffectSiblings, bool RotateBonesForSkinning);
}
