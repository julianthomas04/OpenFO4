using AssetConverter.Havok;
using AssetConverter.Havok.Behavior;
using Xunit;

namespace InstallerTests.Havok
{
    internal sealed record HkVariable(string Name, sbyte Type, int Word);

    internal sealed record HkInterval(int EnterEventId, int ExitEventId, float EnterTime, float ExitTime);

    internal sealed record HkTransition(
        int EventId, int ToStateId, int? Effect = null, int? Condition = null, ushort Flags = 0, HkInterval? TriggerInterval = null);

    internal sealed record HkBinding(string Path, int Variable, sbyte Bit = -1, sbyte Type = 0);

    internal sealed record HkTrigger(float LocalTime, int EventId, string? Payload = null, bool RelativeToEnd = false);

    /// <summary>
    /// Writes behavior graph, character and project packfiles in the Fallout 4 (hk_2014.1, 64-bit) layout on top of <see cref="HkxBuilder"/>.
    /// Offsets are relative to the data section; object sizes are the Havok class sizes.
    /// </summary>
    internal sealed class HkbBuilder
    {
        public const int BindingSet = 0x10;
        public const int NodeName = 0x38;
        public const int ModifierEnable = 0x50;
        public const sbyte TypeBool = 0;
        public const sbyte TypeInt32 = 3;
        public const sbyte TypeReal = 4;
        public const sbyte TypePointer = 5;
        public const sbyte TypeVector4 = 7;

        public HkxBuilder Raw { get; } = new();

        public byte[] Build() => Raw.Build();

        /// <summary>An hkRootLevelContainer whose one variant is a new object of <paramref name="className"/>.</summary>
        public int RootVariant(string className, int size)
        {
            int root = Raw.NewObject("hkRootLevelContainer", 0x10);
            int variants = Raw.Array(root, 0x18, 1);
            Raw.StringField(variants, className);
            Raw.StringField(variants + 0x08, className);
            int obj = Raw.NewObject(className, size);
            Raw.ObjectPtr(variants + 0x10, obj);
            return obj;
        }

        /// <summary>hkbBehaviorGraph with data, string data and initial values; set the root generator with <see cref="SetRoot"/>.</summary>
        public int Graph(string[] events, HkVariable[] variables, float[][]? quads = null, int?[]? variants = null,
            (string Name, sbyte Type)[]? characterProperties = null)
        {
            int graph = RootVariant("hkbBehaviorGraph", 0x1B0);
            Raw.StringField(graph + NodeName, "Test.hkb");
            int data = Raw.NewObject("hkbBehaviorGraphData", 0x70);
            Raw.ObjectPtr(graph + 0xC8, data);
            int strings = Raw.NewObject("hkbBehaviorGraphStringData", 0x50);
            Raw.ObjectPtr(data + 0x68, strings);

            Raw.StringArray(strings + 0x10, events);
            Raw.StringArray(strings + 0x30, variables.Select(v => v.Name).ToArray());
            VariableInfos(data + 0x20, variables.Select(v => v.Type).ToArray());
            var properties = characterProperties ?? [];
            Raw.StringArray(strings + 0x40, properties.Select(p => p.Name).ToArray());
            VariableInfos(data + 0x30, properties.Select(p => p.Type).ToArray());
            Raw.ObjectPtr(data + 0x60, ValueSet(variables.Select(v => v.Word).ToArray(), quads ?? [], variants ?? []));
            return graph;
        }

        public void SetRoot(int graph, int generator) => Raw.ObjectPtr(graph + 0xC0, generator);

        public int ValueSet(int[] words, float[][] quads, int?[] variants)
        {
            int set = Raw.NewObject("hkbVariableValueSet", 0x40);
            int wordArray = Raw.Array(set + 0x10, 4, words.Length);
            for (int i = 0; i < words.Length; i++) Raw.I32(wordArray + i * 4, words[i]);
            int quadArray = Raw.Array(set + 0x20, 16, quads.Length);
            for (int i = 0; i < quads.Length; i++)
                for (int c = 0; c < 4; c++) Raw.F32(quadArray + i * 16 + c * 4, quads[i][c]);
            int variantArray = Raw.Array(set + 0x30, HkxBuilder.PointerSize, variants.Length);
            for (int i = 0; i < variants.Length; i++)
                if (variants[i] is int target) Raw.Ptr(variantArray + i * HkxBuilder.PointerSize, target);
            return set;
        }

        public void VariableInfos(int field, sbyte[] types)
        {
            int infos = Raw.Array(field, 6, types.Length);
            for (int i = 0; i < types.Length; i++) Raw.I8(infos + i * 6 + 4, types[i]);
        }

        /// <summary>An hkbNode subclass object with its name.</summary>
        public int Node(string className, int size, string? name)
        {
            int node = Raw.NewObject(className, size);
            if (name is not null) Raw.StringField(node + NodeName, name);
            return node;
        }

        public int Modifier(string className, int size, string name, bool enable = true)
        {
            int modifier = Node(className, size, name);
            Raw.U8(modifier + ModifierEnable, enable ? (byte)1 : (byte)0);
            return modifier;
        }

        public void Bindings(int bindable, params HkBinding[] bindings)
        {
            int set = Raw.NewObject("hkbVariableBindingSet", 0x28);
            Raw.ObjectPtr(bindable + BindingSet, set);
            Raw.I32(set + 0x20, -1);
            int array = Raw.Array(set + 0x10, 0x28, bindings.Length);
            for (int i = 0; i < bindings.Length; i++)
            {
                int binding = array + i * 0x28;
                Raw.StringField(binding, bindings[i].Path);
                Raw.I32(binding + 0x1C, bindings[i].Variable);
                Raw.I8(binding + 0x20, bindings[i].Bit);
                Raw.I8(binding + 0x21, bindings[i].Type);
            }
        }

        /// <summary>An hkbEvent / hkbEventProperty at <paramref name="field"/>, with an hkbStringEventPayload when a payload is given.</summary>
        public void Event(int field, int id, string? payload = null)
        {
            Raw.I32(field, id);
            if (payload is null) return;
            int payloadObject = Raw.NewObject("hkbStringEventPayload", 0x18);
            Raw.StringField(payloadObject + 0x10, payload);
            Raw.ObjectPtr(field + 0x08, payloadObject);
        }

        public int TransitionArray(params HkTransition[] transitions)
        {
            int obj = Raw.NewObject("hkbStateMachineTransitionInfoArray", 0x28);
            int array = Raw.Array(obj + 0x10, 0x48, transitions.Length);
            for (int i = 0; i < transitions.Length; i++)
            {
                int t = array + i * 0x48;
                var spec = transitions[i];
                foreach (int interval in new[] { t, t + 0x10 })
                {
                    Raw.I32(interval, -1);
                    Raw.I32(interval + 4, -1);
                }
                if (spec.TriggerInterval is { } trigger)
                {
                    Raw.I32(t, trigger.EnterEventId);
                    Raw.I32(t + 0x04, trigger.ExitEventId);
                    Raw.F32(t + 0x08, trigger.EnterTime);
                    Raw.F32(t + 0x0C, trigger.ExitTime);
                }
                if (spec.Effect is int effect) Raw.ObjectPtr(t + 0x20, effect);
                if (spec.Condition is int condition) Raw.ObjectPtr(t + 0x28, condition);
                Raw.I32(t + 0x30, spec.EventId);
                Raw.I32(t + 0x34, spec.ToStateId);
                Raw.U16(t + 0x42, spec.Flags);
            }
            return obj;
        }

        public int StateMachine(string name, int startStateId, params int[] states)
        {
            int sm = Node("hkbStateMachine", 0x150, name);
            Raw.I32(sm + 0x88, -1);
            Raw.I32(sm + 0xA8, startStateId);
            foreach (int eventField in new[] { 0xAC, 0xB0, 0xB4, 0xB8, 0xBC })
                Raw.I32(sm + eventField, -1);
            Raw.I8(sm + 0xC5, 32);
            Raw.PointerArray(sm + 0xD0, states);
            return sm;
        }

        public int State(string name, int stateId, int generator, int? transitions = null)
        {
            int state = Raw.NewObject("hkbStateMachineStateInfo", 0x78);
            Raw.StringField(state + 0x60, name);
            Raw.ObjectPtr(state + 0x58, generator);
            if (transitions is int array) Raw.ObjectPtr(state + 0x50, array);
            Raw.I32(state + 0x68, stateId);
            Raw.F32(state + 0x6C, 1f);
            Raw.U8(state + 0x70, 1);
            return state;
        }

        public int Clip(string name, string animation, sbyte mode = 0, float playbackSpeed = 1f, params HkTrigger[] triggers)
        {
            int clip = Node("hkbClipGenerator", 0x160, name);
            Raw.StringField(clip + 0x90, animation);
            Raw.F32(clip + 0xB0, playbackSpeed);
            Raw.I16(clip + 0xBC, -1);
            Raw.I8(clip + 0xBE, mode);
            if (triggers.Length == 0) return clip;

            int triggerArray = Raw.NewObject("hkbClipTriggerArray", 0x20);
            Raw.ObjectPtr(clip + 0x98, triggerArray);
            int array = Raw.Array(triggerArray + 0x10, 0x20, triggers.Length);
            for (int i = 0; i < triggers.Length; i++)
            {
                int trigger = array + i * 0x20;
                Raw.F32(trigger, triggers[i].LocalTime);
                Event(trigger + 0x08, triggers[i].EventId, triggers[i].Payload);
                Raw.U8(trigger + 0x18, triggers[i].RelativeToEnd ? (byte)1 : (byte)0);
            }
            return clip;
        }

        public int BlendingEffect(string name, float duration, short alignmentBone = -1)
        {
            int effect = Node("hkbBlendingTransitionEffect", 0x140, name);
            Raw.F32(effect + 0xA8, duration);
            Raw.I16(effect + 0xB4, alignmentBone);
            return effect;
        }

        public int BoneWeights(params float[] weights)
        {
            int array = Raw.NewObject("hkbBoneWeightArray", 0x40);
            Raw.F32Array(array + 0x30, weights);
            return array;
        }

        public int BoneIndices(params short[] indices)
        {
            int array = Raw.NewObject("hkbBoneIndexArray", 0x40);
            Raw.I16Array(array + 0x30, indices);
            return array;
        }

        /// <summary>hkbCharacterData with string data and property values; returns the character data object.</summary>
        public int Character(string name, string behavior, HkVariable[] properties, int?[] variants, string[] animations)
        {
            int character = RootVariant("hkbCharacterData", 0xF0);
            int strings = Raw.NewObject("hkbCharacterStringData", 0xE0);
            Raw.ObjectPtr(character + 0xB0, strings);
            Raw.StringField(strings + 0xA0, name);
            Raw.StringField(strings + 0xA8, "Rig\\test.hkt");
            Raw.StringField(strings + 0xB8, behavior);
            Raw.StringArray(strings + 0x50, properties.Select(p => p.Name).ToArray());
            VariableInfos(character + 0x70, properties.Select(p => p.Type).ToArray());
            Raw.ObjectPtr(character + 0x90, ValueSet(properties.Select(p => p.Word).ToArray(), [], variants));

            int bundles = Raw.Array(strings + 0x30, 0x18, 1);
            Raw.StringArray(bundles + 0x08, animations);
            return character;
        }

        public void Mirroring(int character, float[] axis, short[] pairs)
        {
            int info = Raw.NewObject("hkbMirroredSkeletonInfo", 0x40);
            Raw.ObjectPtr(character + 0xB8, info);
            for (int c = 0; c < 4; c++) Raw.F32(info + 0x10 + c * 4, axis[c]);
            Raw.I16Array(info + 0x20, pairs);
        }

        public int Project(string[] characters, string[] behaviors, sbyte defaultEventMode = 0)
        {
            int project = RootVariant("hkbProjectData", 0x30);
            Raw.I8(project + 0x28, defaultEventMode);
            int strings = Raw.NewObject("hkbProjectStringData", 0x80);
            Raw.ObjectPtr(project + 0x20, strings);
            Raw.StringArray(strings + 0x20, behaviors);
            Raw.StringArray(strings + 0x30, characters);
            return project;
        }
    }

    /// <summary>Minimal packfiles of each kind a behavior graph unit holds, which the unit converter writes as JSON.</summary>
    internal static class HkbSampleFiles
    {
        public static byte[] Behavior()
        {
            var builder = new HkbBuilder();
            int graph = builder.Graph(["E0"], []);
            builder.SetRoot(graph, builder.Node("BSBehaviorGraphSwapGenerator", 0xA0, "Swap"));
            return builder.Build();
        }

        public static byte[] Character(string name = "Dog")
        {
            var builder = new HkbBuilder();
            builder.Character(name, "Behaviors\\Root.hkx", [], [], []);
            return builder.Build();
        }

        public static byte[] Project(string character = "Dog")
        {
            var builder = new HkbBuilder();
            builder.Project([$"Characters\\{character}.hkx"], []);
            return builder.Build();
        }
    }

    /// <summary>Runs the behavior converter on built packfiles against a three-bone skeleton.</summary>
    internal static class HkbConvert
    {
        public const string File = "Behaviors/Test.hkx";

        public static readonly string[] Bones = ["Root", "Spine", "Head"];

        public static HavokBehaviorConversion Run(HkbBuilder builder) => Convert(builder.Build(), File, Bones);

        public static HavokBehaviorConversion Convert(byte[] data, string file, IReadOnlyList<string> bones, BehaviorDecoderRegistry? registry = null) =>
            HavokBehaviorConverter.Convert(HavokPackfile.Load(data), file, bones, registry ?? BehaviorDecoderRegistry.Default);

        public static BehaviorFileDocument Behavior(HkbBuilder builder) => Assert.IsType<BehaviorFileDocument>(Run(builder).Document);

        /// <summary>A graph with events E0 and E1 and no variables whose root generator <paramref name="root"/> creates.</summary>
        public static HavokBehaviorConversion WithRoot(Func<HkbBuilder, int> root)
        {
            var builder = new HkbBuilder();
            int graph = builder.Graph(["E0", "E1"], []);
            builder.SetRoot(graph, root(builder));
            return Run(builder);
        }

        public static BehaviorNode Node(IBehaviorDocument document, string className) =>
            Assert.IsType<BehaviorFileDocument>(document).Nodes.Single(n => n.ClassName == className);

        public static T Fields<T>(IBehaviorDocument document, string className) => Assert.IsType<T>(Node(document, className).Fields);

        public static BehaviorNode NodeById(IBehaviorDocument document, int? id) =>
            Assert.IsType<BehaviorFileDocument>(document).Nodes.Single(n => n.Id == id);
    }
}
