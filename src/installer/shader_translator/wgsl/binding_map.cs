using AssetConverter.ShaderTranslation.Dxbc;

namespace AssetConverter.ShaderTranslation.Wgsl
{
    public enum TextureOverride { None, Color, Depth }

    /// <summary>
    /// Where a DXBC register lives in WGSL. <see cref="UavFormat"/> (WGSL storage texel format such as <c>r32float</c>) is required
    /// for typed UAVs; <see cref="ShaderBindingMap.Sequential"/> fills it with a default when it builds the bindings. <see cref="Name"/> must be a module-unique identifier (prefix it with the
    /// shader name). An <see cref="External"/> binding is not declared by the emitter: the wrapper declares a global of that
    /// name with a compatible type. <see cref="DefaultedUavFormat"/> marks a <see cref="UavFormat"/> that is a stand-in chosen without
    /// a manifest entry (Stand-in L1).
    /// </summary>
    public sealed record ResourceBinding(string Name, int Group, int Binding, bool External = false, TextureOverride TextureOverride = TextureOverride.None, string? UavFormat = null, bool DefaultedUavFormat = false);

    /// <summary>Maps cbN / tN / sN / uN register numbers to WGSL bindings.</summary>
    public sealed class ShaderBindingMap
    {
        public IDictionary<int, ResourceBinding> ConstantBuffers { get; } = new Dictionary<int, ResourceBinding>();
        public IDictionary<int, ResourceBinding> Resources { get; } = new Dictionary<int, ResourceBinding>();
        public IDictionary<int, ResourceBinding> Samplers { get; } = new Dictionary<int, ResourceBinding>();
        public IDictionary<int, ResourceBinding> UnorderedAccess { get; } = new Dictionary<int, ResourceBinding>();

        /// <summary>
        /// Group 0, bindings numbered in declaration order (constant buffers, samplers, resources, UAVs). Typed UAVs get the stand-in
        /// format of <see cref="DefaultUavFormat"/> (Stand-in L1); a map built from a manifest names the real format instead.
        /// </summary>
        public static ShaderBindingMap Sequential(Sm5Program program, string namePrefix)
        {
            var map = new ShaderBindingMap();
            int next = 0;
            Add(map.ConstantBuffers, program, Opcode.DclConstantBuffer, "cb", namePrefix, ref next);
            Add(map.Samplers, program, Opcode.DclSampler, "s", namePrefix, ref next);
            foreach (var op in new[] { Opcode.DclResource, Opcode.DclResourceRaw, Opcode.DclResourceStructured })
                Add(map.Resources, program, op, "t", namePrefix, ref next);
            foreach (var op in new[] { Opcode.DclUavTyped, Opcode.DclUavRaw, Opcode.DclUavStructured })
                Add(map.UnorderedAccess, program, op, "u", namePrefix, ref next,
                    op == Opcode.DclUavTyped ? register => DefaultUavFormat.Choose(program, namePrefix, register) : null);
            return map;
        }

        private static void Add(IDictionary<int, ResourceBinding> target, Sm5Program program, Opcode opcode, string prefix, string namePrefix, ref int next,
            Func<int, string>? defaultFormat = null)
        {
            foreach (var ins in program.Instructions.Where(i => i.Opcode == opcode))
            {
                int register = ins.Operands[0].ImmediateIndex0;
                string? format = defaultFormat?.Invoke(register);
                target[register] = new ResourceBinding($"{namePrefix}_{prefix}{register}", 0, next++, UavFormat: format, DefaultedUavFormat: format != null);
            }
        }
    }
}
