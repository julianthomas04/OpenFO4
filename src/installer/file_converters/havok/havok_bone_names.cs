namespace AssetConverter.Havok
{
    public static class HavokBoneNames
    {
        /// <summary>Throws <see cref="HavokDuplicateBoneNameException"/> for the first name that appears twice.</summary>
        public static void RequireUnique(IEnumerable<string> boneNames)
        {
            ArgumentNullException.ThrowIfNull(boneNames);
            var seen = new HashSet<string>(StringComparer.Ordinal);
            foreach (string name in boneNames)
                if (!seen.Add(name))
                    throw new HavokDuplicateBoneNameException(name);
        }
    }
}
