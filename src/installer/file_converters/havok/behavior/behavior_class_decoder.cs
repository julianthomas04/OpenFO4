namespace AssetConverter.Havok.Behavior
{
    /// <summary>Decodes the members of one Havok class into its JSON "fields" record.</summary>
    public interface IBehaviorClassDecoder
    {
        string ClassName { get; }

        /// <summary>True for hkbBindable subclasses: their variable bindings are decoded generically.</summary>
        bool IsBindable { get; }

        string? ReadName(HavokObjectReader node);

        object DecodeFields(HavokObjectReader node, BehaviorDecodeContext context);
    }

    /// <summary>Havok class names several readers and the decode context refer to.</summary>
    public static class HkbClassNames
    {
        public const string BindingSet = "hkbVariableBindingSet";
        public const string ValueSet = "hkbVariableValueSet";
    }

    /// <summary>Member offsets of the base classes every behavior node shares (hk_2014.1.0-r1, 64-bit).</summary>
    public static class HkbBaseLayout
    {
        /// <summary>hkbBindable::variableBindingSet.</summary>
        public const int VariableBindingSet = 0x10;

        /// <summary>hkbNode::name.</summary>
        public const int NodeName = 0x38;

        /// <summary>hkbModifier::enable.</summary>
        public const int ModifierEnable = 0x50;

        public static bool ModifierEnabled(HavokObjectReader modifier) => modifier.Bool(ModifierEnable);
    }

    /// <summary>A decoder for an hkbNode subclass (generators, modifiers, transition effects): bindable and named.</summary>
    public abstract class HkbNodeDecoder<TFields> : IBehaviorClassDecoder where TFields : class
    {
        public abstract string ClassName { get; }

        public bool IsBindable => true;

        public string? ReadName(HavokObjectReader node) => node.StringAt(HkbBaseLayout.NodeName);

        public object DecodeFields(HavokObjectReader node, BehaviorDecodeContext context) => Decode(node, context);

        protected abstract TFields Decode(HavokObjectReader node, BehaviorDecodeContext context);
    }

    /// <summary>A decoder for an hkbBindable that is not an hkbNode (state infos, blender children, bone arrays): bindable, unnamed.</summary>
    public abstract class HkbBindableDecoder<TFields> : IBehaviorClassDecoder where TFields : class
    {
        public abstract string ClassName { get; }

        public bool IsBindable => true;

        public virtual string? ReadName(HavokObjectReader node) => null;

        public object DecodeFields(HavokObjectReader node, BehaviorDecodeContext context) => Decode(node, context);

        protected abstract TFields Decode(HavokObjectReader node, BehaviorDecodeContext context);
    }
}
