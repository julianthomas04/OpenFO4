using AssetConverter;
using Xunit;

namespace InstallerTests
{
    public class ArchivePathTests
    {
        [Theory]
        [InlineData(@"Meshes\Actors\Dog\skeleton.hkx", true)]
        [InlineData("meshes/actors/dog/skeleton.HKX", true)]
        [InlineData(@"Meshes\Other\skeleton.hkx", false)]
        [InlineData(@"Meshes\Actors\Dog\skeleton.nif", false)]
        public void MatchesIgnoresCaseAndSlashDirection(string path, bool expected)
        {
            Assert.Equal(expected, ArchivePath.Matches(path, @"Meshes\Actors\", ".hkx"));
        }

        [Theory]
        [InlineData("Meshes/Actors/Dog/Animations/walk.hkx", true)]
        [InlineData("Meshes/Furniture/CryoPod/CryoPod01.hkx", true)]
        [InlineData("meshes\\genericbehaviors\\stagescycle\\behaviors\\behavior.HKX", true)]
        [InlineData("Meshes/AnimTextData/AnimationOffsets/walk.txt", false)]
        [InlineData("Meshes/Actors/Dog/Animations/walk.hkx.txt", false)]
        public void TheHkxRuleTakesEveryHkxFileAndNothingElse(string path, bool expected)
        {
            Assert.Equal(expected, HavokAnimationStage.IsHkx(path));
        }

        [Fact]
        public void ComparerTreatsCaseAndSlashDirectionAsNoDifference()
        {
            var set = new HashSet<string>(ArchivePath.Comparer) { @"Meshes\A\x.nif" };

            Assert.Contains("meshes/a/X.NIF", set);
            Assert.DoesNotContain(@"meshes\a\y.nif", set);
        }
    }
}
