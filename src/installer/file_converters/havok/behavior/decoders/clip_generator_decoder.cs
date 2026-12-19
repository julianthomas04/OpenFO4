namespace AssetConverter.Havok.Behavior.Decoders
{
    public sealed class ClipGeneratorDecoder : HkbNodeDecoder<ClipGeneratorFields>
    {
        private const string TriggerArrayClass = "hkbClipTriggerArray";

        private const int AnimationName = 0x90;
        private const int Triggers = 0x98;
        private const int CropStartAmountLocalTime = 0xA4;
        private const int CropEndAmountLocalTime = 0xA8;
        private const int StartTime = 0xAC;
        private const int PlaybackSpeed = 0xB0;
        private const int EnforcedDuration = 0xB4;
        private const int UserControlledTimeFraction = 0xB8;
        private const int Mode = 0xBE;
        private const int Flags = 0xBF;

        // hkbClipTriggerArray, hkbClipTrigger
        private const int TriggerArrayTriggers = 0x10;
        private const int TriggerSize = 0x20;
        private const int TriggerLocalTime = 0x00;
        private const int TriggerEvent = 0x08;
        private const int TriggerRelativeToEndOfClip = 0x18;
        private const int TriggerAcyclic = 0x19;
        private const int TriggerIsAnnotation = 0x1A;

        public override string ClassName => "hkbClipGenerator";

        protected override ClipGeneratorFields Decode(HavokObjectReader node, BehaviorDecodeContext context) => new(
            node.StringAt(AnimationName),
            ReadTriggers(node, context),
            node.Real(CropStartAmountLocalTime),
            node.Real(CropEndAmountLocalTime),
            node.Real(StartTime),
            node.Real(PlaybackSpeed),
            node.Real(EnforcedDuration),
            node.Real(UserControlledTimeFraction),
            BehaviorEnums.Name(node.I8(Mode), BehaviorEnums.PlaybackModes, "clip playback mode"),
            BehaviorEnums.Flags(node.U8(Flags), BehaviorEnums.ClipFlags, "clip flags", context.Diagnostics));

        private static List<ClipTrigger> ReadTriggers(HavokObjectReader node, BehaviorDecodeContext context)
        {
            var array = context.Inline(node, Triggers, TriggerArrayClass, "clip triggers");
            if (array is null) return new List<ClipTrigger>();

            return array.Value.StructArray(TriggerArrayTriggers, TriggerSize, "clip triggers")
                .Select(trigger => new ClipTrigger(
                    trigger.Real(TriggerLocalTime),
                    BehaviorStructs.ReadEvent(trigger.Struct(TriggerEvent), context, "clip trigger event"),
                    trigger.Bool(TriggerRelativeToEndOfClip),
                    trigger.Bool(TriggerAcyclic),
                    trigger.Bool(TriggerIsAnnotation)))
                .ToList();
        }
    }
}
