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
}
