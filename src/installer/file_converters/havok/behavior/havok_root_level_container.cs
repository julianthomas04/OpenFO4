namespace AssetConverter.Havok.Behavior
{
    /// <summary>The objects an hkRootLevelContainer names as its top-level variants.</summary>
    public static class HavokRootLevelContainer
    {
        private const string ContainerClass = "hkRootLevelContainer";
        private const int NamedVariants = 0x00;
        private const int NamedVariantSize = 0x18;
        private const int VariantObject = 0x10;

        public static IReadOnlyList<HavokObject> Variants(HavokPackfile pack)
        {
            ArgumentNullException.ThrowIfNull(pack);
            var roots = pack.ObjectsOfClass(ContainerClass).ToList();
            if (roots.Count != 1)
                throw new HavokFormatException($"Expected one {ContainerClass}, found {roots.Count}");

            var container = new HavokObjectReader(pack, roots[0].Offset);
            return container.StructArray(NamedVariants, NamedVariantSize, "root variants")
                .Select(variant => variant.PointerAt(VariantObject))
                .OfType<int>()
                .Select(target => pack.RequireObjectAt(target, "root variant"))
                .ToList();
        }
    }
}
