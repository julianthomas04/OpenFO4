namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// Reads variable (and character property) tables: the hkbVariableInfo array gives each type, a name table gives the names, and an
    /// hkbVariableValueSet gives the initial values. A word value holds bools, integers and floats directly; for vectors and quaternions
    /// it indexes the quad values, for pointers the variant values.
    /// </summary>
    public static class BehaviorVariableReader
    {
        private const int InfoSize = 6;
        private const int InfoType = 4;

        // hkbVariableValueSet
        private const int WordValues = 0x10;
        private const int QuadValues = 0x20;
        private const int VariantValues = 0x30;
        private const int WordSize = 4;
        private const int QuadSize = 16;

        /// <summary>Resolves a pointer variable's initial value: the variant's index in the value set and its target (null for a null pointer).</summary>
        public delegate object? PointerInitial(int variantIndex, int? variantTarget);

        public static IReadOnlyList<string> ReadTypes(HavokObjectReader owner, int infosField, string what) =>
            owner.StructArray(infosField, InfoSize, what)
                .Select(info => BehaviorEnums.Name(info.I8(InfoType), BehaviorEnums.VariableTypes, $"{what} type"))
                .ToList();

        public static List<BehaviorVariable> Read(
            IReadOnlyList<string> names, IReadOnlyList<string> types, HavokObjectReader? values, PointerInitial pointerInitial, string what)
        {
            ArgumentNullException.ThrowIfNull(names);
            ArgumentNullException.ThrowIfNull(types);
            ArgumentNullException.ThrowIfNull(pointerInitial);
            if (names.Count != types.Count)
                throw new HavokFormatException($"{what}: {names.Count} names but {types.Count} infos");
            if (values is null)
                return names.Select((name, i) => new BehaviorVariable(name, types[i], null)).ToList();

            var set = values.Value;
            var words = set.Array(WordValues, WordSize, $"{what} word values");
            if (words.Count != names.Count)
                throw new HavokFormatException($"{what}: {names.Count} variables but {words.Count} initial values");
            var quads = set.Array(QuadValues, QuadSize, $"{what} quad values");
            var variants = set.PointerArray(VariantValues, $"{what} variant values");

            var variables = new List<BehaviorVariable>(names.Count);
            for (int i = 0; i < names.Count; i++)
            {
                var word = new HavokObjectReader(set.Pack, words.DataOffset + i * WordSize);
                string type = types[i];
                object? initial = type switch
                {
                    "bool" => word.I32(0) != 0,
                    "int8" or "int16" or "int32" => word.I32(0),
                    "real" => word.Real(0),
                    "pointer" => ReadPointer(word.I32(0), variants, pointerInitial, $"{what} '{names[i]}'"),
                    "vector3" or "vector4" or "quaternion" => ReadQuad(word.I32(0), quads, set.Pack, $"{what} '{names[i]}'"),
                    _ => throw new HavokFormatException($"{what} '{names[i]}': unhandled variable type '{type}'"),
                };
                variables.Add(new BehaviorVariable(names[i], type, initial));
            }
            return variables;
        }

        private static object? ReadPointer(int index, IReadOnlyList<int?> variants, PointerInitial pointerInitial, string what)
        {
            if (index < 0 || index >= variants.Count)
                throw new HavokFormatException($"{what}: variant index {index} outside [0, {variants.Count})");
            return pointerInitial(index, variants[index]);
        }

        private static IReadOnlyList<float> ReadQuad(int index, HavokArrayRef quads, HavokPackfile pack, string what)
        {
            if (index < 0 || index >= quads.Count)
                throw new HavokFormatException($"{what}: quad index {index} outside [0, {quads.Count})");
            return new HavokObjectReader(pack, quads.DataOffset + index * QuadSize).Vector4(0);
        }
    }
}
