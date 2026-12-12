using System.Text.Json;
using System.Text.Json.Serialization;

namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// The engine-facing JSON written for Havok behavior, character and project files. Field names follow the Havok member names
    /// (camelCase) so a variable binding's member path names the JSON field it drives. Node references are node ids.
    /// </summary>
    public static class BehaviorJson
    {
        public const int SchemaVersion = 1;

        private static readonly JsonSerializerOptions Options = new() { WriteIndented = true, PropertyNamingPolicy = JsonNamingPolicy.CamelCase };

        /// <summary>
        /// Serializes by runtime type, so the per-class node field records and variable values keep their members. Lines end with "\n" on
        /// every platform, so the output is byte-identical wherever it is converted.
        /// </summary>
        public static string Serialize(IBehaviorDocument document)
        {
            ArgumentNullException.ThrowIfNull(document);
            return JsonSerializer.Serialize(document, document.GetType(), Options).ReplaceLineEndings("\n");
        }
    }

    public interface IBehaviorDocument
    {
        int Schema { get; }

        /// <summary>Source file, '/' separated, relative to the unit folder.</summary>
        string File { get; }
    }

    /// <param name="Events">Event names; every event id in the file indexes this list.</param>
    /// <param name="Variables">Graph variables; a binding of type "variable" indexes this list.</param>
    /// <param name="CharacterProperties">The character properties the graph uses; a binding of type "characterProperty" indexes this list.</param>
    /// <param name="Nodes">Every object reachable from the root, ordered by id.</param>
    /// <param name="Root">Node id of the graph's root generator.</param>
    public sealed record BehaviorFileDocument(
        int Schema, string File, IReadOnlyList<string> Events, IReadOnlyList<BehaviorVariable> Variables,
        IReadOnlyList<BehaviorCharacterProperty> CharacterProperties, IReadOnlyList<BehaviorNode> Nodes, int Root) : IBehaviorDocument;

    /// <param name="Rig">Raw rig (skeleton) file name.</param>
    /// <param name="Behavior">Raw file name of the root behavior graph.</param>
    /// <param name="Variables">Character properties with their initial values; a pointer property holds the id of a bone weight or bone index array.</param>
    /// <param name="Animations">Raw animation file names the character lists, in file order.</param>
    public sealed record CharacterFileDocument(
        int Schema, string File, string? Name, string? Rig, string? Behavior, IReadOnlyList<BehaviorVariable> Variables,
        IReadOnlyList<CharacterBoneWeightArray> BoneWeightArrays, IReadOnlyList<CharacterBoneIndexArray> BoneIndexArrays,
        CharacterMirroring? Mirroring, IReadOnlyList<string> Animations) : IBehaviorDocument;

    /// <param name="Characters">Raw character file names.</param>
    /// <param name="Behaviors">Raw behavior file names the project lists (the root graph of a character is named by the character file).</param>
    /// <param name="DefaultEventMode">What a transition effect's <c>eventMode: default</c> resolves to: one of default, processAll, ignoreFromGenerator, ignoreToGenerator.</param>
    public sealed record ProjectFileDocument(
        int Schema, string File, IReadOnlyList<string> Characters, IReadOnlyList<string> Behaviors, string DefaultEventMode) : IBehaviorDocument;

    /// <param name="Type">One of bool, int8, int16, int32, real, pointer, vector3, vector4, quaternion.</param>
    /// <param name="Initial">bool, integer, number, [x, y, z, w] for vectors and quaternions, or a reference (node id / array id) or null for pointers.</param>
    public sealed record BehaviorVariable(string Name, string Type, object? Initial);

    public sealed record BehaviorCharacterProperty(string Name, string Type);

    /// <param name="Fields">The class's decoded members; null for an opaque node of a class the installer does not decode.</param>
    public sealed record BehaviorNode(
        int Id, [property: JsonPropertyName("class")] string ClassName, string? Name, object? Fields, IReadOnlyList<BehaviorBinding> Bindings);

    /// <param name="MemberPath">Havok member path, e.g. "blendParameter" or "hands:0/controlData/targetPosition".</param>
    /// <param name="BitIndex">Bit of an integer member the binding drives; -1 for the whole member.</param>
    /// <param name="BindingType">"variable" or "characterProperty": the list <paramref name="VariableIndex"/> indexes.</param>
    public sealed record BehaviorBinding(string MemberPath, int VariableIndex, int BitIndex, string BindingType);

    /// <param name="Id">Index into the file's events; -1 for none.</param>
    public sealed record BehaviorEvent(int Id, string? Payload);

    public sealed record BehaviorTimeInterval(int EnterEventId, int ExitEventId, float EnterTime, float ExitTime);

    /// <param name="TriggerInterval">Null unless the useTriggerInterval flag is set.</param>
    /// <param name="InitiateInterval">Null unless the useInitiateInterval flag is set.</param>
    /// <param name="Transition">Node id of the transition effect.</param>
    /// <param name="Condition">Node id of the condition.</param>
    public sealed record BehaviorTransition(
        BehaviorTimeInterval? TriggerInterval, BehaviorTimeInterval? InitiateInterval, int? Transition, int? Condition, int EventId,
        int ToStateId, int FromNestedStateId, int ToNestedStateId, int Priority, IReadOnlyList<string> Flags);

    /// <param name="Id">The value a pointer character property holds to name this array.</param>
    public sealed record CharacterBoneWeightArray(int Id, IReadOnlyDictionary<string, float> BoneWeights);

    public sealed record CharacterBoneIndexArray(int Id, IReadOnlyList<string> Bones);

    /// <param name="BonePairs">Each bone mapped to the bone it mirrors onto.</param>
    public sealed record CharacterMirroring(IReadOnlyList<float> MirrorAxis, IReadOnlyDictionary<string, string> BonePairs);
}
