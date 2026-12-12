using System.Text;

namespace AssetConverter.Havok.Behavior
{
    /// <summary>
    /// State of one file conversion. Hands out node ids for referenced objects in discovery order (the first reference gets id 0),
    /// decodes every referenced object once, and gives decoders the bone names and the diagnostics.
    /// </summary>
    public sealed class BehaviorDecodeContext
    {
        private const int MaxOpaqueNameLength = 256;
        private const int PointerSize = 8;
        private const int MaxPointerArrayEntries = 4096;

        private readonly BehaviorDecoderRegistry _registry;
        private readonly Dictionary<int, int> _ids = new();
        private readonly Queue<(HavokObject Object, int Id)> _pending = new();
        private readonly int[] _objectOffsets;
        private readonly int _dataEnd;

        public BehaviorDecodeContext(HavokPackfile pack, BoneNameMap bones, BehaviorDiagnostics diagnostics, BehaviorDecoderRegistry registry)
        {
            Pack = pack ?? throw new ArgumentNullException(nameof(pack));
            Bones = bones ?? throw new ArgumentNullException(nameof(bones));
            Diagnostics = diagnostics ?? throw new ArgumentNullException(nameof(diagnostics));
            _registry = registry ?? throw new ArgumentNullException(nameof(registry));
            _objectOffsets = pack.Objects.Select(o => o.Offset).ToArray();
            var data = pack.Sections.FirstOrDefault(s => s.Name == HavokPackfile.DataSectionName)
                ?? throw new HavokFormatException($"Packfile has no '{HavokPackfile.DataSectionName}' section");
            _dataEnd = data.Start + data.DataLength;
        }

        public HavokPackfile Pack { get; }

        public BoneNameMap Bones { get; }

        public BehaviorDiagnostics Diagnostics { get; }

        public HavokObjectReader Reader(HavokObject havokObject) => new(Pack, havokObject.Offset);

        /// <summary>Node id of the object the pointer targets, queued for decoding on first sight; null for a null pointer.</summary>
        public int? NodeRef(int? target, string what)
        {
            if (target is null) return null;
            if (_ids.TryGetValue(target.Value, out int id)) return id;

            var havokObject = Pack.RequireObjectAt(target.Value, what);
            id = _ids.Count;
            _ids.Add(target.Value, id);
            _pending.Enqueue((havokObject, id));
            return id;
        }

        public int? NodeRef(HavokObjectReader owner, int field, string what) => NodeRef(owner.PointerAt(field), what);

        /// <summary>Node ids of an hkArray of node pointers; a null entry is corrupt data.</summary>
        public IReadOnlyList<int> NodeRefs(HavokObjectReader owner, int field, string what)
        {
            var targets = owner.PointerArray(field, what);
            var ids = new int[targets.Count];
            for (int i = 0; i < ids.Length; i++)
                ids[i] = NodeRef(targets[i], what) ?? throw new HavokFormatException($"{what}: entry {i} is a null pointer");
            return ids;
        }

        /// <summary>
        /// The helper object a container decodes inline (transition arrays, trigger arrays, value sets, string data); null for a null
        /// pointer. Any other class is an error: the container cannot be decoded without it.
        /// </summary>
        public HavokObjectReader? Inline(HavokObjectReader owner, int field, string expectedClass, string what)
        {
            int? target = owner.PointerAt(field);
            if (target is null) return null;
            var havokObject = Pack.RequireObjectAt(target.Value, what);
            if (havokObject.ClassName != expectedClass)
                throw new HavokUnsupportedClassException(what, havokObject.ClassName);
            return new HavokObjectReader(Pack, havokObject.Offset);
        }

        public HavokObjectReader RequireInline(HavokObjectReader owner, int field, string expectedClass, string what) =>
            Inline(owner, field, expectedClass, what) ?? throw new HavokFormatException($"{what}: unexpected null pointer");

        /// <summary>
        /// Decodes every queued node, including the ones their decoding discovers, and returns all nodes ordered by id: ids are handed
        /// out in queue order and the queue is first in, first out.
        /// </summary>
        public IReadOnlyList<BehaviorNode> DecodeReachableNodes()
        {
            var nodes = new List<BehaviorNode>();
            while (_pending.TryDequeue(out var next))
                nodes.Add(Decode(next.Object, next.Id));
            return nodes;
        }

        private BehaviorNode Decode(HavokObject havokObject, int id)
        {
            var reader = Reader(havokObject);
            var decoder = _registry.Find(havokObject.ClassName);
            if (decoder is null)
                return DecodeOpaque(havokObject, id, reader);

            string what = $"{havokObject.ClassName} node {id}";
            var bindings = decoder.IsBindable ? BehaviorStructs.ReadBindings(reader, this, what) : Array.Empty<BehaviorBinding>();
            return new BehaviorNode(id, havokObject.ClassName, decoder.ReadName(reader), decoder.DecodeFields(reader, this), bindings);
        }

        /// <summary>
        /// Keeps the class and, where the object visibly has them, the hkbNode name and the bindings: a fixup at the member's offset
        /// that points at a printable string or an hkbVariableBindingSet, inside the object's extent. The objects it points at are not
        /// followed, so the subtree below it is cut; that is reported.
        /// </summary>
        private BehaviorNode DecodeOpaque(HavokObject havokObject, int id, HavokObjectReader reader)
        {
            Diagnostics.Unsupported(havokObject.ClassName);
            int extent = ObjectEnd(havokObject.Offset) - havokObject.Offset;
            string? name = extent >= HkbBaseLayout.NodeName + PointerSize ? ReadOpaqueName(havokObject.Offset + HkbBaseLayout.NodeName) : null;
            bool hasBindings = extent >= HkbBaseLayout.VariableBindingSet + PointerSize && PointsAtBindingSet(havokObject.Offset + HkbBaseLayout.VariableBindingSet);
            var bindings = hasBindings ? BehaviorStructs.ReadBindings(reader, this, $"{havokObject.ClassName} node {id}") : Array.Empty<BehaviorBinding>();
            WarnAboutCutSubtree(havokObject, id, extent);
            return new BehaviorNode(id, havokObject.ClassName, name, null, bindings);
        }

        /// <summary>Warns when the opaque object points at other objects (directly or through a pointer array) besides its binding set.</summary>
        private void WarnAboutCutSubtree(HavokObject opaque, int id, int extent)
        {
            var childClasses = new SortedSet<string>(StringComparer.Ordinal);
            for (int field = opaque.Offset; field + PointerSize <= opaque.Offset + extent; field += PointerSize)
            {
                if (field == opaque.Offset + HkbBaseLayout.VariableBindingSet || !Pack.HasPointer(field)) continue;
                foreach (var child in ObjectsBehind(field))
                    childClasses.Add(child.ClassName);
            }
            if (childClasses.Count > 0)
                Diagnostics.Warn($"{opaque.ClassName} node {id} is opaque: the objects below it are not converted ({string.Join(", ", childClasses)})");
        }

        /// <summary>
        /// The object the pointer at <paramref name="field"/> targets or, when it targets none, the objects the entries of an hkArray of
        /// pointers point at (the element count follows the pointer). Null entries are skipped, so a leading null hides nothing.
        /// </summary>
        private IEnumerable<HavokObject> ObjectsBehind(int field)
        {
            int target = Pack.ReadPointer(field) ?? throw new HavokFormatException($"Fixup at {field} resolved to null");
            if (Pack.TryGetObjectAt(target) is { } direct)
            {
                yield return direct;
                yield break;
            }
            uint count = Pack.Bytes.U32(field + PointerSize);
            for (int entry = 0; entry < Math.Min(count, MaxPointerArrayEntries); entry++)
            {
                int slot = target + entry * PointerSize;
                if (Pack.HasPointer(slot) && Pack.TryGetObjectAt(Pack.ReadPointer(slot)) is { } child)
                    yield return child;
            }
        }

        private int ObjectEnd(int offset)
        {
            int index = Array.BinarySearch(_objectOffsets, offset);
            return index >= 0 && index + 1 < _objectOffsets.Length ? _objectOffsets[index + 1] : _dataEnd;
        }

        private bool PointsAtBindingSet(int field)
        {
            if (!Pack.HasPointer(field)) return false;
            int? target = Pack.ReadPointer(field);
            int index = target is null ? -1 : Array.BinarySearch(_objectOffsets, target.Value);
            return index >= 0 && Pack.Objects[index].ClassName == HkbClassNames.BindingSet;
        }

        private string? ReadOpaqueName(int field)
        {
            if (!Pack.HasPointer(field)) return null;
            int target = Pack.ReadPointer(field) ?? throw new HavokFormatException($"Fixup at {field} resolved to null");
            var bytes = Pack.Bytes.Slice(target, Math.Min(MaxOpaqueNameLength, Pack.Bytes.Length - target), "opaque node name");
            int end = bytes.IndexOf((byte)0);
            if (end <= 0) return null;
            var text = bytes[..end];
            return text.IndexOfAnyExceptInRange((byte)0x20, (byte)0x7E) >= 0 ? null : Encoding.ASCII.GetString(text);
        }
    }
}
