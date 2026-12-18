using AssetConverter.ShaderTranslation.Archive;
using AssetConverter.ShaderTranslation.Installation;
using InstallerTests.Support;
using Xunit;

namespace InstallerTests.ShaderTranslation
{
    /// <summary>
    /// Resolves every checked-in manifest hash against the shader archive of the install named by <c>OPENFO4_FO4_PATH</c>. Explicit: run with <c>-- xUnit.Explicit=only</c>.
    /// </summary>
    public class ShaderManifestRealInstallTests
    {
        [Fact(Explicit = true)]
        public void EveryManifestShaderResolvesInTheGamesShaderArchive()
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");
            var manifest = ShaderManifestReader.Parse(RepoFiles.ReadAllText(ShaderManifestReader.RepoRelativePath), ShaderManifestReader.RepoRelativePath);
            var resolver = new ShaderSourceResolver(ShaderArchiveReader.ReadFxp(ShaderTranslateStep.ShadersArchivePath(game!)));

            var missing = new List<string>();
            foreach (var shader in manifest.Shaders)
            {
                try
                {
                    resolver.Resolve(shader);
                }
                catch (ShaderTranslateStepException)
                {
                    missing.Add($"{shader.Name} ({((ShaderHashSource)shader.Source).Sha256})");
                }
            }

            Assert.True(missing.Count == 0, $"{missing.Count} of {manifest.Shaders.Count} manifest shaders are not in the game's shader archive: {string.Join(", ", missing)}");
        }
    }
}
