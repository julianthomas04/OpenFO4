using System.Security.Cryptography;
using AssetConverter.ShaderTranslation.Archive;

namespace AssetConverter.ShaderTranslation.Installation
{
    public sealed record ResolvedShaderSource(FxpEntry Entry, string Sha256);

    /// <summary>
    /// Finds the archive entry behind a <see cref="ManifestShader"/>. The SHA-256 index of the archive is built once, on first use, and
    /// maps every hash to the entry with the lowest blob id so that twins in the archive resolve deterministically.
    /// </summary>
    public sealed class ShaderSourceResolver
    {
        private readonly FxpFile _fxp;
        private readonly Lazy<Dictionary<string, FxpEntry>> _entriesByHash;

        public ShaderSourceResolver(FxpFile fxp)
        {
            _fxp = fxp;
            _entriesByHash = new Lazy<Dictionary<string, FxpEntry>>(IndexByHash);
        }

        public ResolvedShaderSource Resolve(ManifestShader shader) => shader.Source switch
        {
            ShaderHashSource source => ResolveByHash(shader.Name, source.Sha256),
            ShaderBlobSource source => ResolveByBlob(shader.Name, source.BlobId),
            _ => throw new ShaderTranslateStepException($"shader '{shader.Name}': unsupported source {shader.Source.GetType().Name}."),
        };

        public static string HashOf(FxpEntry entry) => Convert.ToHexString(SHA256.HashData(entry.Dxbc.Span)).ToLowerInvariant();

        private ResolvedShaderSource ResolveByHash(string name, string sha256) =>
            _entriesByHash.Value.TryGetValue(sha256, out var entry)
                ? new ResolvedShaderSource(entry, sha256)
                : throw new ShaderTranslateStepException(
                    $"shader '{name}': no entry of the shader archive has the SHA-256 {sha256}. This game version's shader archive (Fallout4 - Shaders.ba2 / Shaders011.fxp) is not the expected one.");

        private ResolvedShaderSource ResolveByBlob(string name, int blobId)
        {
            var entry = _fxp.Entries.FirstOrDefault(e => e.BlobId == blobId)
                ?? throw new ShaderTranslateStepException($"shader '{name}' (blob {blobId}): the shader archive has no such blob (it has {_fxp.Entries.Count}).");
            return new ResolvedShaderSource(entry, HashOf(entry));
        }

        private Dictionary<string, FxpEntry> IndexByHash()
        {
            var index = new Dictionary<string, FxpEntry>(StringComparer.Ordinal);
            foreach (var entry in _fxp.Entries.OrderBy(e => e.BlobId))
                index.TryAdd(HashOf(entry), entry);
            return index;
        }
    }
}
