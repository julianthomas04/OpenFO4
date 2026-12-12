namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// Reads the members of one Havok object or inline struct by their offset from its start, so a decoder states each offset once.
    /// Pointers, strings and arrays go through the packfile's fixup tables; every read is bounds-checked.
    /// </summary>
    public readonly struct HavokObjectReader
    {
        private const int PointerSize = 8;

        public HavokObjectReader(HavokPackfile pack, int offset)
        {
            Pack = pack ?? throw new ArgumentNullException(nameof(pack));
            Offset = offset;
        }

        public HavokPackfile Pack { get; }

        /// <summary>Absolute file offset of the object or struct.</summary>
        public int Offset { get; }

        public bool Bool(int field) => Pack.Bytes.U8(Offset + field) != 0;

        public sbyte I8(int field) => unchecked((sbyte)Pack.Bytes.U8(Offset + field));

        public byte U8(int field) => Pack.Bytes.U8(Offset + field);

        public short I16(int field) => Pack.Bytes.I16(Offset + field);

        public ushort U16(int field) => Pack.Bytes.U16(Offset + field);

        public int I32(int field) => Pack.Bytes.I32(Offset + field);

        public uint U32(int field) => Pack.Bytes.U32(Offset + field);

        /// <summary>A finite float; JSON cannot carry NaN or infinities, and Havok data never holds them on purpose.</summary>
        public float Real(int field)
        {
            float value = Pack.Bytes.F32(Offset + field);
            if (!float.IsFinite(value))
                throw new HavokFormatException($"Non-finite float {value} at offset {Offset + field}");
            return value;
        }

        /// <summary>An hkVector4 or hkQuaternion as x, y, z, w.</summary>
        public IReadOnlyList<float> Vector4(int field) => new[] { Real(field), Real(field + 4), Real(field + 8), Real(field + 12) };

        public string? StringAt(int field) => Pack.ReadString(Offset + field);

        /// <summary>Absolute offset the pointer at <paramref name="field"/> targets; null for a null pointer.</summary>
        public int? PointerAt(int field) => Pack.ReadPointer(Offset + field);

        public HavokArrayRef Array(int field, int elementSize, string what) => Pack.ReadArray(Offset + field, elementSize, what);

        /// <summary>Reader for the inline struct at <paramref name="field"/>.</summary>
        public HavokObjectReader Struct(int field) => new(Pack, Offset + field);

        /// <summary>Readers for each element of an hkArray of inline structs.</summary>
        public IReadOnlyList<HavokObjectReader> StructArray(int field, int elementSize, string what)
        {
            var array = Array(field, elementSize, what);
            var elements = new HavokObjectReader[array.Count];
            for (int i = 0; i < elements.Length; i++)
                elements[i] = new HavokObjectReader(Pack, array.DataOffset + i * elementSize);
            return elements;
        }

        /// <summary>The targets of an hkArray of pointers; null entries stay null.</summary>
        public IReadOnlyList<int?> PointerArray(int field, string what)
        {
            var array = Array(field, PointerSize, what);
            var targets = new int?[array.Count];
            for (int i = 0; i < targets.Length; i++)
                targets[i] = Pack.ReadPointer(array.DataOffset + i * PointerSize);
            return targets;
        }

        /// <summary>An hkArray of string pointers; a null entry is an error because every Havok name table is dense.</summary>
        public IReadOnlyList<string> StringArray(int field, string what)
        {
            var array = Array(field, PointerSize, what);
            var strings = new string[array.Count];
            for (int i = 0; i < strings.Length; i++)
                strings[i] = Pack.ReadString(array.DataOffset + i * PointerSize)
                    ?? throw new HavokFormatException($"{what}: entry {i} is a null string");
            return strings;
        }

        public IReadOnlyList<float> RealArray(int field, string what)
        {
            var array = Array(field, sizeof(float), what);
            var values = new float[array.Count];
            var elements = new HavokObjectReader(Pack, array.DataOffset);
            for (int i = 0; i < values.Length; i++)
                values[i] = elements.Real(i * sizeof(float));
            return values;
        }

        public IReadOnlyList<short> I16Array(int field, string what)
        {
            var array = Array(field, sizeof(short), what);
            var values = new short[array.Count];
            for (int i = 0; i < values.Length; i++)
                values[i] = Pack.Bytes.I16(array.DataOffset + i * sizeof(short));
            return values;
        }

        /// <summary>True when any byte in [<paramref name="start"/>, <paramref name="end"/>) is set.</summary>
        public bool AnyNonZero(int start, int end) =>
            Pack.Bytes.Slice(Offset + start, end - start, "object bytes").IndexOfAnyExcept((byte)0) >= 0;
    }
}
