// Class layouts here were derived from DSMapStudio's HKX2 class definitions (MIT) and xEdit's definitions (MPL-2.0), used as format references only,
// and confirmed against installed files.
using AssetConverter.Havok.Behavior.Decoders;

namespace AssetConverter.Havok.Behavior
{
    /// <summary>The node decoders by Havok class name; a class without a decoder becomes an opaque node.</summary>
    public sealed class BehaviorDecoderRegistry
    {
        private readonly Dictionary<string, IBehaviorClassDecoder> _decoders = new(StringComparer.Ordinal);

        public BehaviorDecoderRegistry(IEnumerable<IBehaviorClassDecoder> decoders)
        {
            ArgumentNullException.ThrowIfNull(decoders);
            foreach (var decoder in decoders)
            {
                if (!_decoders.TryAdd(decoder.ClassName, decoder))
                    throw new ArgumentException($"More than one decoder for class '{decoder.ClassName}'", nameof(decoders));
            }
        }

        /// <summary>Every decoder the installer ships.</summary>
        public static BehaviorDecoderRegistry Default { get; } = new(new IBehaviorClassDecoder[]
        {
            new StateMachineDecoder(),
            new StateMachineStateInfoDecoder(),
            new ClipGeneratorDecoder(),
            new BlenderGeneratorDecoder(),
            new BlenderGeneratorChildDecoder(),
            new ManualSelectorGeneratorDecoder(),
            new ModifierGeneratorDecoder(),
            new BlendingTransitionEffectDecoder(),
            new ExpressionConditionDecoder(),
            new BoneWeightArrayDecoder(),
            new BoneIndexArrayDecoder(),
            new ModifierListDecoder(),
            new EventDrivenModifierDecoder(),
            new EventsFromRangeModifierDecoder(),
            new EvaluateExpressionModifierDecoder(),
            new HkbTimerModifierDecoder(),
            new GetHandleOnBoneModifierDecoder(),
            new HandIkControlsModifierDecoder(),
            new IsActiveModifierDecoder(),
            new TimerModifierDecoder(),
            new EventOnDeactivateModifierDecoder(),
            new EventOnFalseToTrueModifierDecoder(),
            new InterpValueModifierDecoder(),
            new ModifyOnceModifierDecoder(),
            new EventEveryNEventsModifierDecoder(),
            new AssignVariablesModifierDecoder(),
            new DynamicAnimationTaggingGeneratorDecoder(),
            new BehaviorReferenceGeneratorDecoder(),
            new ReferencePoseGeneratorDecoder(),
            new BehaviorGraphSwapGeneratorDecoder(),
            new BoneSwitchGeneratorDecoder(),
            new BoneSwitchGeneratorBoneDataDecoder(),
            new StateTaggingGeneratorDecoder(),
            new GamebryoSequenceGeneratorDecoder(),
            new DampingModifierDecoder(),
            new JigglerModifierDecoder(),
            new JigglerGroupDecoder(),
        });

        public IBehaviorClassDecoder? Find(string className) => _decoders.GetValueOrDefault(className);
    }
}
