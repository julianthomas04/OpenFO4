using System.Buffers.Binary;
using System.Security.Cryptography;
using AssetConverter.ShaderTranslation.Archive;

namespace AssetConverter.ShaderTranslation.Installation
{
    /// <summary>The header and entries (ascending blob id) of one FXP group.</summary>
    public sealed record FxpFamilyGroup(FxpGroupHeader Header, IReadOnlyList<FxpEntry> Entries);

    /// <summary>
    /// Finds the FXP group of a manifest family and proves it is the group the manifest was written for, before anything is read from it.
    /// </summary>
    public static class FxpFamilyLocator
    {
        /// <exception cref="ShaderTranslateStepException">The archive lacks the group, or the group's fingerprint differs from the manifest's.</exception>
        public static FxpFamilyGroup Locate(FxpFile fxp, ManifestFamily family)
        {
            string label = $"family '{family.Family}' (FXP group {family.FxpGroup})";
            if (family.FxpGroup >= fxp.Groups.Count)
                throw new ShaderTranslateStepException($"{label}: the shader archive has only {fxp.Groups.Count} groups. {UnexpectedArchive}");
            var group = ReadGroup(fxp, family.FxpGroup);
            string actual = Fingerprint(group);
            if (actual != family.Fingerprint)
                throw new ShaderTranslateStepException($"{label}: the group's fingerprint is {actual} but the manifest expects {family.Fingerprint}. {UnexpectedArchive}");
            return group;
        }

        /// <summary>
        /// Lowercase hex SHA-256 over <c>u32le(entry count) || u32le(vertex shader count)</c>, then per entry in ascending blob id
        /// <c>u32le(descriptor) || sha256(Dxbc)</c> (the 32 raw hash bytes). It binds the group's size, vertex/pixel split, order, descriptors and every shader's bytes.
        /// </summary>
        internal static string Fingerprint(FxpFile fxp, int fxpGroup) => Fingerprint(ReadGroup(fxp, fxpGroup));

        private static string Fingerprint(FxpFamilyGroup group)
        {
            using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            Span<byte> word = stackalloc byte[sizeof(uint)];
            AppendWord(hash, word, (uint)group.Entries.Count);
            AppendWord(hash, word, group.Header.VertexShaderCount);
            foreach (var entry in group.Entries)
            {
                AppendWord(hash, word, entry.Descriptor);
                hash.AppendData(SHA256.HashData(entry.Dxbc.Span));
            }
            return Convert.ToHexString(hash.GetHashAndReset()).ToLowerInvariant();
        }

        private static FxpFamilyGroup ReadGroup(FxpFile fxp, int fxpGroup) =>
            new(fxp.Groups[fxpGroup], fxp.Entries.Where(e => e.GroupIndex == fxpGroup).OrderBy(e => e.BlobId).ToList());

        private static void AppendWord(IncrementalHash hash, Span<byte> word, uint value)
        {
            BinaryPrimitives.WriteUInt32LittleEndian(word, value);
            hash.AppendData(word);
        }

        internal const string UnexpectedArchive = "This game version's shader archive (Fallout4 - Shaders.ba2 / Shaders011.fxp) is not the expected one.";
    }
}
