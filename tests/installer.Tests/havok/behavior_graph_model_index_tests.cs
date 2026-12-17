using System.Text.Json;
using AssetConverter;
using AssetConverter.Havok;
using InstallerTests.Archives;
using Xunit;

namespace InstallerTests.Havok
{
    public sealed class BehaviorGraphModelIndexTests : IDisposable
    {
        private static CancellationToken Ct => TestContext.Current.CancellationToken;

        private readonly ArchiveTempDir _dir = new();

        private string StagingRoot => Path.Combine(_dir.Path, "staging");

        private string StagedMeshes => Path.Combine(StagingRoot, "Meshes");

        private string MeshesOut => Path.Combine(_dir.Path, "assets", "meshes");

        public void Dispose() => _dir.Dispose();

        private void Stage(string relative, byte[] bytes)
        {
            string path = Path.Combine(StagedMeshes, relative);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllBytes(path, bytes);
        }

        private BehaviorGraphModelIndexResult Build() => BehaviorGraphModelIndex.Build(StagedMeshes, degreeOfParallelism: 2, Ct);

        [Fact]
        public void Build_MapsEachModelThatNamesAGraphToItsProjectAndSkipsTheOthers()
        {
            Stage(@"Furniture\CryoPod\CryoPod02.nif", BehaviorGraphNif.Build(@"GenericBehaviors\StagesCycle\StagesCycle.hkx"));
            Stage(@"Furniture\CryoPod\CryoPod01.NIF", BehaviorGraphNif.Build(@"Furniture\CryoPod\CryoPod01.hkx"));
            Stage(@"Props\Plain.nif", BehaviorGraphNif.Build());

            var result = Build();

            Assert.Equal(3, result.NifsRead);
            Assert.Empty(result.Problems);
            Assert.Equal(
                new Dictionary<string, string>
                {
                    ["furniture/cryopod/cryopod01.nif"] = "furniture/cryopod/cryopod01.hkx",
                    ["furniture/cryopod/cryopod02.nif"] = "genericbehaviors/stagescycle/stagescycle.hkx",
                },
                result.Models);
        }

        [Fact]
        public void Build_ALeadingMeshesFolderInTheGraphPathIsDropped()
        {
            Stage(@"a.nif", BehaviorGraphNif.Build(@"Meshes\Furniture\Pod\Pod.hkx"));
            Stage(@"b.nif", BehaviorGraphNif.Build(@"MESHES/Furniture/Pod/Pod.hkx"));

            var result = Build();

            Assert.All(result.Models.Values, project => Assert.Equal("furniture/pod/pod.hkx", project));
            Assert.Equal(2, result.Models.Count);
        }

        [Fact]
        public void Build_AnUnreadableNifIsReportedByItsPathAndTheOtherModelsAreStillIndexed()
        {
            Stage(@"Bad\Broken.nif", new byte[300]);
            Stage(@"Good\Pod.nif", BehaviorGraphNif.Build("Pod.hkx"));

            var result = Build();

            Assert.Equal("pod.hkx", Assert.Single(result.Models).Value);
            Assert.Equal(2, result.NifsRead);
            Assert.StartsWith("bad/broken.nif: unreadable", Assert.Single(result.Problems), StringComparison.Ordinal);
        }

        [Fact]
        public void Build_AModelNamingSeveralGraphsIsIndexedByTheFirstAndReported()
        {
            Stage(@"pod.nif", BehaviorGraphNif.Build("One.hkx", "Two.hkx"));

            var result = Build();

            Assert.Equal("one.hkx", Assert.Single(result.Models).Value);
            Assert.Contains("names 2 behavior graphs", Assert.Single(result.Problems), StringComparison.Ordinal);
        }

        [Fact]
        public void Build_AGraphBlockWithoutAProjectFileIsReportedAndNotIndexed()
        {
            Stage(@"pod.nif", BehaviorGraphNif.Build(""));

            var result = Build();

            Assert.Empty(result.Models);
            Assert.Contains("names no project file", Assert.Single(result.Problems), StringComparison.Ordinal);
        }

        [Fact]
        public void Build_WithoutTheStagedMeshesFolderFailsInsteadOfReturningAnEmptyIndex()
        {
            Assert.Throws<DirectoryNotFoundException>(Build);
        }

        [Fact]
        public void Write_PutsTheModelsInOrdinalKeyOrderWhateverOrderTheyComeIn()
        {
            string path = Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName);
            var models = new Dictionary<string, string>
            {
                ["props/b.nif"] = "b.hkx",
                ["furniture/a.nif"] = "a.hkx",
                ["furniture/_a.nif"] = "a2.hkx",
            };

            BehaviorGraphModelIndex.Write(path, models);

            using var document = JsonDocument.Parse(File.ReadAllText(path));
            Assert.Equal(1, document.RootElement.GetProperty("version").GetInt32());
            Assert.Equal(["furniture/_a.nif", "furniture/a.nif", "props/b.nif"], document.RootElement.GetProperty("models").EnumerateObject().Select(m => m.Name));
        }

        [Fact]
        public void Write_IsByteIdenticalForTheSameModelsAndLeavesNoTemporaryFile()
        {
            string path = Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName);
            string other = Path.Combine(MeshesOut, "other.json");

            BehaviorGraphModelIndex.Write(path, new Dictionary<string, string> { ["a.nif"] = "x.hkx", ["b.nif"] = "y.hkx" });
            BehaviorGraphModelIndex.Write(other, new Dictionary<string, string> { ["b.nif"] = "y.hkx", ["a.nif"] = "x.hkx" });

            Assert.Equal(File.ReadAllBytes(path), File.ReadAllBytes(other));
            Assert.Empty(Directory.EnumerateFiles(MeshesOut, "*.tmp"));
        }

        [Fact]
        public void Write_TheDocumentIsOneLinePerModelWithLfLineEnds()
        {
            string path = Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName);

            BehaviorGraphModelIndex.Write(path, new Dictionary<string, string> { ["furniture/cryopod/cryopod02.nif"] = "genericbehaviors/stagescycle/stagescycle.hkx" });

            Assert.Equal(
                "{\n  \"version\": 1,\n  \"models\": {\n    \"furniture/cryopod/cryopod02.nif\": \"genericbehaviors/stagescycle/stagescycle.hkx\"\n  }\n}",
                File.ReadAllText(path));
        }

        [Fact]
        public void TheStageWritesTheIndexBesideTheConvertedMeshes()
        {
            Stage(@"Furniture\CryoPod\CryoPod02.nif", BehaviorGraphNif.Build(@"GenericBehaviors\StagesCycle\StagesCycle.hkx"));

            var result = HavokAnimationStage.IndexBehaviorGraphModels(StagingRoot, MeshesOut, Ct);

            Assert.Single(result.Models);
            using var document = JsonDocument.Parse(File.ReadAllText(Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName)));
            Assert.Equal(
                "genericbehaviors/stagescycle/stagescycle.hkx",
                document.RootElement.GetProperty("models").GetProperty("furniture/cryopod/cryopod02.nif").GetString());
        }

        [Fact]
        public void TheStageFailsClearlyWhenTheMeshesAreNotStagedAndWritesNoIndex()
        {
            var thrown = Assert.Throws<DirectoryNotFoundException>(() => HavokAnimationStage.IndexBehaviorGraphModels(StagingRoot, MeshesOut, Ct));

            Assert.Contains("cannot be indexed", thrown.Message, StringComparison.Ordinal);
            Assert.False(File.Exists(Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName)));
        }
    }
}
