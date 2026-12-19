using AssetConverter.ShaderTranslation.Archive;
using AssetConverter.ShaderTranslation.Installation;
using InstallerTests.Support;
using Xunit;

namespace InstallerTests.ShaderTranslation
{
    /// <summary>
    /// Resolves the checked-in manifest against the shader archive of the install named by <c>OPENFO4_FO4_PATH</c>. Explicit: run with <c>-- xUnit.Explicit=only</c>.
    /// </summary>
    public class ShaderManifestRealInstallTests
    {
        private static (ShaderManifest Manifest, FxpFile Fxp) LoadManifestAndArchive()
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");
            var manifest = ShaderManifestReader.Parse(RepoFiles.ReadAllText(ShaderManifestReader.RepoRelativePath), ShaderManifestReader.RepoRelativePath);
            return (manifest, ShaderArchiveReader.ReadFxp(ShaderTranslateStep.ShadersArchivePath(game!)));
        }

        [Fact(Explicit = true)]
        public void EveryManifestShaderResolvesInTheGamesShaderArchive()
        {
            var (manifest, fxp) = LoadManifestAndArchive();
            var resolver = new ShaderSourceResolver(fxp);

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

        [Fact(Explicit = true)]
        public void EveryManifestFamilyFingerprintMatchesTheGamesShaderArchive()
        {
            var (manifest, fxp) = LoadManifestAndArchive();

            var mismatching = new List<string>();
            foreach (var family in manifest.Families)
            {
                try
                {
                    FxpFamilyLocator.Locate(fxp, family);
                }
                catch (ShaderTranslateStepException ex)
                {
                    mismatching.Add(ex.Message);
                }
            }

            Assert.True(mismatching.Count == 0, $"{mismatching.Count} of {manifest.Families.Count} manifest families do not match the game's shader archive: {string.Join(" | ", mismatching)}");
        }
    }
}
