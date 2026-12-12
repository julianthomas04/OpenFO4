namespace AssetConverter.Havok.Behavior
{
    /// <summary>hkbBehaviorGraph with its hkbBehaviorGraphData and hkbBehaviorGraphStringData: names, variables and the node graph.</summary>
    public static class BehaviorGraphReader
    {
        public const string GraphClass = "hkbBehaviorGraph";
        private const string DataClass = "hkbBehaviorGraphData";
        private const string StringDataClass = "hkbBehaviorGraphStringData";
        private const string ValueSetClass = "hkbVariableValueSet";

        // hkbBehaviorGraph
        private const int RootGenerator = 0xC0;
        private const int Data = 0xC8;
        // hkbBehaviorGraphData
        private const int VariableInfos = 0x20;
        private const int CharacterPropertyInfos = 0x30;
        private const int VariableInitialValues = 0x60;
        private const int StringData = 0x68;
        // hkbBehaviorGraphStringData
        private const int EventNames = 0x10;
        private const int VariableNames = 0x30;
        private const int CharacterPropertyNames = 0x40;

        public static BehaviorFileDocument Read(HavokObject graphObject, string file, BehaviorDecodeContext context)
        {
            ArgumentNullException.ThrowIfNull(graphObject);
            ArgumentNullException.ThrowIfNull(context);
            var graph = context.Reader(graphObject);
            int root = context.NodeRef(graph, RootGenerator, "behavior graph root")
                ?? throw new HavokFormatException("Behavior graph has no root generator");

            var data = context.RequireInline(graph, Data, DataClass, "behavior graph data");
            var strings = context.Inline(data, StringData, StringDataClass, "behavior graph string data");
            var variables = BehaviorVariableReader.Read(
                Names(strings, VariableNames, "variable names"),
                BehaviorVariableReader.ReadTypes(data, VariableInfos, "variable infos"),
                context.Inline(data, VariableInitialValues, ValueSetClass, "variable initial values"),
                (_, target) => context.NodeRef(target, "pointer variable value"),
                "variables");

            var propertyNames = Names(strings, CharacterPropertyNames, "character property names");
            var propertyTypes = BehaviorVariableReader.ReadTypes(data, CharacterPropertyInfos, "character property infos");
            if (propertyNames.Count != propertyTypes.Count)
                throw new HavokFormatException($"{propertyNames.Count} character property names but {propertyTypes.Count} infos");

            return new BehaviorFileDocument(
                BehaviorJson.SchemaVersion, file,
                Names(strings, EventNames, "event names"),
                variables,
                propertyNames.Select((name, i) => new BehaviorCharacterProperty(name, propertyTypes[i])).ToList(),
                context.DecodeReachableNodes(),
                root);
        }

        private static IReadOnlyList<string> Names(HavokObjectReader? strings, int field, string what) =>
            strings is null ? Array.Empty<string>() : strings.Value.StringArray(field, what);
    }
}
