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
        public void TheAssembledFileReadsLikeAWrittenOne()
        {
            Assert.Equal(["Pod.hkx"], Read(BehaviorGraphNif.BuildAssembled()));
        }

        [Fact]
        public void AGraphFileNamingAHeaderStringThatDoesNotExistFailsWithTheReaderException()
        {
            var thrown = Assert.Throws<NifBehaviorGraphException>(() => Read(BehaviorGraphNif.BuildAssembled(graphStringIndex: 7)));

            Assert.Contains("header string 7 of 2", thrown.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void AGraphFileWithoutAStringIndexReadsAsEmpty()
        {
            Assert.Equal([""], Read(BehaviorGraphNif.BuildAssembled(graphStringIndex: -1)));
        }

        [Theory]
        [InlineData("block count", uint.MaxValue, 2u, 24u, 9u)]
        [InlineData("header string count", 1u, uint.MaxValue, 24u, 9u)]
        [InlineData("block type name", 1u, 2u, uint.MaxValue, 9u)]
        [InlineData("blocks claim", 1u, 2u, 24u, uint.MaxValue)]
        public void ACountInTheHeaderThatTheFileCannotHoldFailsWithTheReaderExceptionBeforeAnythingIsAllocatedByIt(
            string reason, uint blockCount, uint stringCount, uint blockTypeNameLength, uint blockSize)
        {
            var thrown = Assert.Throws<NifBehaviorGraphException>(
                () => Read(BehaviorGraphNif.BuildAssembled(blockCount: blockCount, stringCount: stringCount, blockTypeNameLength: blockTypeNameLength, blockSize: blockSize)));

            Assert.Contains(reason, thrown.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void AnyHandfulOfCorruptedBytesEndsInAResultOrTheReaderExceptionNeverInAnotherException()
        {
            byte[] nif = BehaviorGraphNif.Build("First.hkx", @"GenericBehaviors\StagesCycle\StagesCycle.hkx", "Third.hkx");
            var random = new Random(7);
            for (int attempt = 0; attempt < 3000; attempt++)
            {
                byte[] damaged = (byte[])nif.Clone();
                for (int edit = random.Next(1, 4); edit > 0; edit--)
                    damaged[random.Next(damaged.Length)] = (byte)random.Next(256);

                try
                {
                    Read(damaged);
                }
                catch (NifBehaviorGraphException)
                {
                }
            }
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
