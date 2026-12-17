using AssetConverter;
using Xunit;

namespace InstallerTests
{
    public class NifBehaviorGraphReaderTests
    {
        private static IReadOnlyList<string> Read(byte[] nif) => NifBehaviorGraphReader.Read(new MemoryStream(nif));

        [Fact]
        public void ReturnsTheProjectFileOfTheBehaviorGraphExtraData()
        {
            Assert.Equal([@"Furniture\CryoPod\CryoPod01.hkx"], Read(BehaviorGraphNif.Build(@"Furniture\CryoPod\CryoPod01.hkx")));
        }

        [Fact]
        public void ReturnsNothingForAModelThatNamesNoGraph()
        {
            Assert.Empty(Read(BehaviorGraphNif.Build()));
        }

        [Fact]
        public void ReturnsEveryGraphBlockInBlockOrderEvenThoughTheyDifferInLength()
        {
            var read = Read(BehaviorGraphNif.Build("First.hkx", @"GenericBehaviors\StagesCycle\StagesCycle.hkx", "Third.hkx"));

            Assert.Equal(["First.hkx", @"GenericBehaviors\StagesCycle\StagesCycle.hkx", "Third.hkx"], read);
        }

        [Fact]
        public void ReadsTheGraphBlockOfAFileFromDisk()
        {
            using var dir = new Archives.ArchiveTempDir();
            string path = Path.Combine(dir.Path, "pod.nif");
            File.WriteAllBytes(path, BehaviorGraphNif.Build("Pod.hkx"));

            Assert.Equal(["Pod.hkx"], NifBehaviorGraphReader.Read(path));
        }

        [Fact]
        public void AFileThatIsNoNifFailsWithTheReaderException()
        {
            Assert.Throws<NifBehaviorGraphException>(() => Read(new byte[300]));
        }

        [Fact]
        public void AHeaderCutShortFailsWithTheReaderException()
        {
            byte[] nif = BehaviorGraphNif.Build("Pod.hkx");

            Assert.Throws<NifBehaviorGraphException>(() => Read(nif[..60]));
        }

        [Fact]
        public void AFileCutBeforeTheGraphBlockFailsWithTheReaderException()
        {
            byte[] nif = BehaviorGraphNif.Build("Pod.hkx");
            int graphBlockPayloadLength = 4 + 4 + 1;

            Assert.Throws<NifBehaviorGraphException>(() => Read(nif[..^(graphBlockPayloadLength + 20)]));
        }
    }
}
