namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// Havok enum and flag values as the camelCase value names written to JSON (the Havok name without its common prefix).
    /// An enum value outside its table is corrupt data; an unknown flag bit is kept as "bitN" and reported.
    /// </summary>
    public static class BehaviorEnums
    {
        public static readonly IReadOnlyList<string> VariableTypes =
            new[] { "bool", "int8", "int16", "int32", "real", "pointer", "vector3", "vector4", "quaternion" };

        public static readonly IReadOnlyList<string> PlaybackModes = new[] { "singlePlay", "looping", "userControlled", "pingPong" };

        public static readonly IReadOnlyList<string> StartStateModes = new[] { "default", "sync", "random", "chooser" };

        public static readonly IReadOnlyList<string> StateMachineSelfTransitionModes =
            new[] { "noTransition", "transitionToStartState", "forceTransitionToStartState" };

        public static readonly IReadOnlyList<string> TransitionEffectSelfTransitionModes =
            new[] { "continueIfCyclicBlendIfAcyclic", "continue", "reset", "blend" };

        public static readonly IReadOnlyList<string> TransitionEffectEventModes =
            new[] { "default", "processAll", "ignoreFromGenerator", "ignoreToGenerator" };

        public static readonly IReadOnlyList<string> BlendingEndModes =
            new[] { "none", "transitionUntilEndOfFromGenerator", "capDurationAtEndOfFromGenerator" };

        public static readonly IReadOnlyList<string> BlendCurves = new[] { "smooth", "linear", "linearToSmooth", "smoothToLinear" };

        public static readonly IReadOnlyList<string> EventRangeModes = new[] { "sendOnEnterRange", "sendWhenInRange" };

        public static readonly IReadOnlyList<string> ExpressionEventModes =
            new[] { "sendOnce", "sendOnTrue", "sendOnFalseToTrue", "sendEveryFrameOnceTrue" };

        public static readonly IReadOnlyList<string> HandleChangeModes = new[] { "abrupt", "constantVelocity" };

        public static readonly IReadOnlyList<string> JiggleCoordinates = new[] { "world", "model" };

        /// <summary>Flag names by bit; null marks a bit with no known meaning.</summary>
        public static readonly IReadOnlyList<string?> TransitionFlags = new[]
        {
            "useTriggerInterval", "useInitiateInterval", "uninterruptibleWhilePlaying", "uninterruptibleWhileDelayed", "delayStateChange",
            "disabled", "disallowReturnToPreviousState", "disallowRandomTransition", "disableCondition",
            "allowSelfTransitionByTransitionFromAnyState", "isGlobalWildcard", "isLocalWildcard", "fromNestedStateIdIsValid",
            "toNestedStateIdIsValid", "abutAtEndOfFromGenerator",
        };

        public static readonly IReadOnlyList<string?> BlenderFlags = new[]
        {
            "sync", null, "smoothGeneratorWeights", "dontDeactivateChildrenWithZeroWeights", "parametricBlend", "isParametricBlendCyclic",
            "forceDensePose", "blendMotionOfAdditiveAnimations", "useVelocitySynchronization",
        };

        public static readonly IReadOnlyList<string?> ClipFlags = new[]
        {
            "continueMotionAtEnd", "syncHalfCycleInPingPongMode", "mirror", "forceDensePose", "dontConvertAnnotationsToTriggers", "ignoreMotion",
        };

        public static readonly IReadOnlyList<string?> BlendingTransitionFlags = new[]
        {
            "ignoreFromWorldFromModel", "sync", "ignoreToWorldFromModel", "ignoreToWorldFromModelRotation",
        };

        public const int TransitionFlagUseTriggerInterval = 1 << 0;
        public const int TransitionFlagUseInitiateInterval = 1 << 1;

        public static string Name(int value, IReadOnlyList<string> names, string what)
        {
            ArgumentNullException.ThrowIfNull(names);
            if (value < 0 || value >= names.Count)
                throw new HavokFormatException($"{what}: enum value {value} outside [0, {names.Count})");
            return names[value];
        }

        public static IReadOnlyList<string> Flags(uint bits, IReadOnlyList<string?> names, string what, BehaviorDiagnostics diagnostics)
        {
            ArgumentNullException.ThrowIfNull(names);
            ArgumentNullException.ThrowIfNull(diagnostics);
            var set = new List<string>();
            for (int bit = 0; bit < 32; bit++)
            {
                if ((bits & (1u << bit)) == 0) continue;
                string? name = bit < names.Count ? names[bit] : null;
                if (name is null)
                {
                    name = $"bit{bit}";
                    diagnostics.Warn($"{what}: unknown flag bit {bit} kept as '{name}'");
                }
                set.Add(name);
            }
            return set;
        }
    }
}
