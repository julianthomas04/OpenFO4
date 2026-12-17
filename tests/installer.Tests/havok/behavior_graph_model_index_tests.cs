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

        private static Dictionary<string, string[]> Flat(BehaviorGraphModelIndexResult result) =>
            result.Models.ToDictionary(model => model.Key, model => model.Value.ToArray());

        private static IReadOnlyDictionary<string, IReadOnlyList<string>> Models(params (string Model, string[] Projects)[] models) =>
            models.ToDictionary(model => model.Model, model => (IReadOnlyList<string>)model.Projects);

        private static BehaviorGraphModelIndexResult Result(int read, string[] unreadable, int indexed, int problems) =>
            new(
                Enumerable.Range(0, indexed).ToDictionary(i => $"m{i}.nif", _ => (IReadOnlyList<string>)["x.hkx"]),
                read, unreadable, 0, [.. Enumerable.Range(0, problems).Select(i => $"problem {i}")]);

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
                new Dictionary<string, string[]>
                {
                    ["furniture/cryopod/cryopod01.nif"] = ["furniture/cryopod/cryopod01.hkx"],
                    ["furniture/cryopod/cryopod02.nif"] = ["genericbehaviors/stagescycle/stagescycle.hkx"],
                },
                Flat(result));
        }

        [Fact]
        public void Build_ALeadingMeshesFolderInTheGraphPathIsDropped()
        {
            Stage(@"a.nif", BehaviorGraphNif.Build(@"Meshes\Furniture\Pod\Pod.hkx"));
            Stage(@"b.nif", BehaviorGraphNif.Build(@"MESHES/Furniture/Pod/Pod.hkx"));

            var result = Build();

            Assert.Equal(2, result.Models.Count);
            Assert.All(result.Models.Values, projects => Assert.Equal(["furniture/pod/pod.hkx"], projects));
        }

        [Fact]
        public void Build_AnUnreadableNifIsReportedByItsPathAndTheOtherModelsAreStillIndexed()
        {
            Stage(@"Bad\Broken.nif", new byte[300]);
            Stage(@"Good\Pod.nif", BehaviorGraphNif.Build("Pod.hkx"));

            var result = Build();

            Assert.Equal(["pod.hkx"], Assert.Single(result.Models).Value);
            Assert.Equal((2, 1), (result.NifsRead, result.Unreadable));
            Assert.StartsWith("bad/broken.nif: unreadable", Assert.Single(result.Problems), StringComparison.Ordinal);
        }

        [Fact]
        public void Build_AModelNamingSeveralGraphsKeepsEachOnceInBlockOrderAndIsCounted()
        {
            Stage(@"pod.nif", BehaviorGraphNif.Build("Two.hkx", "One.hkx", "two.HKX"));
            Stage(@"single.nif", BehaviorGraphNif.Build("One.hkx"));

            var result = Build();

            Assert.Equal(["two.hkx", "one.hkx"], result.Models["pod.nif"]);
            Assert.Equal(["one.hkx"], result.Models["single.nif"]);
            Assert.Equal(1, result.ModelsWithSeveralGraphs);
            Assert.Empty(result.Problems);
        }

        [Fact]
        public void Build_AGraphBlockWithoutAProjectFileIsReportedAndNotIndexed()
        {
            Stage(@"pod.nif", BehaviorGraphNif.Build(""));

            var result = Build();

            Assert.Empty(result.Models);
            Assert.Contains("names no project file", Assert.Single(result.Problems), StringComparison.Ordinal);
            Assert.Equal(0, result.Unreadable);
        }

        [Fact]
        public void Build_WithoutTheStagedMeshesFolderFailsInsteadOfReturningAnEmptyIndex()
        {
            Assert.Throws<DirectoryNotFoundException>(Build);
        }

        [Fact]
        public void Build_AnUnexpectedFailureOfTheScanSurfacesWithItsOwnTypeNotWrappedInAnAggregate()
        {
            Stage(@"a.nif", BehaviorGraphNif.Build("A.hkx"));
            Stage(@"b.nif", BehaviorGraphNif.Build("B.hkx"));

            Assert.Throws<InvalidOperationException>(() =>
                BehaviorGraphModelIndex.Build(StagedMeshes, 2, _ => throw new InvalidOperationException("the reader failed"), Ct));
        }

        [Fact]
        public void RequireUsable_AcceptsAScanWithoutUnreadableNifs()
        {
            BehaviorGraphModelIndex.RequireUsable(Result(read: 100, unreadable: [], indexed: 50, problems: 0));
            BehaviorGraphModelIndex.RequireUsable(Result(read: 100, unreadable: [], indexed: 0, problems: 0));
        }

        [Fact]
        public void RequireUsable_RefusesAScanThatReadNifsAndIndexedNoneWhileProblemsExist()
        {
            var thrown = Assert.Throws<InvalidOperationException>(() => BehaviorGraphModelIndex.RequireUsable(Result(read: 5, unreadable: [], indexed: 0, problems: 2)));

            Assert.Contains("not writing an empty index", thrown.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void RequireUsable_RefusesASingleUnreadableNifAmongManyReadableOnes()
        {
            var thrown = Assert.Throws<InvalidOperationException>(() => BehaviorGraphModelIndex.RequireUsable(Result(read: 100000, unreadable: ["props/broken.nif"], indexed: 50, problems: 1)));

            Assert.Contains("1 of 100000 staged NIFs are unreadable", thrown.Message, StringComparison.Ordinal);
            Assert.Contains("props/broken.nif", thrown.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void RequireUsable_AcceptsAnUnreadableNifThatIsListedAsAnException()
        {
            var listed = new HashSet<string>(StringComparer.Ordinal) { "props/known_bad.nif" };

            BehaviorGraphModelIndex.RequireUsable(Result(read: 100, unreadable: ["props/known_bad.nif"], indexed: 50, problems: 1), listed);

            Assert.Throws<InvalidOperationException>(() =>
                BehaviorGraphModelIndex.RequireUsable(Result(read: 100, unreadable: ["props/known_bad.nif", "props/other.nif"], indexed: 50, problems: 2), listed));
        }

        [Fact]
        public void TheDefaultExceptionListIsEmpty()
        {
            Assert.Empty(BehaviorGraphModelIndex.UnreadableModelExceptions);
        }

        [Fact]
        public void Write_PutsTheModelsInOrdinalKeyOrderWhateverOrderTheyComeIn()
        {
            string path = Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName);

            BehaviorGraphModelIndex.Write(path, Models(("props/b.nif", ["b.hkx"]), ("furniture/a.nif", ["a.hkx"]), ("furniture/_a.nif", ["a2.hkx"])));

            using var document = JsonDocument.Parse(File.ReadAllText(path));
            Assert.Equal(1, document.RootElement.GetProperty("version").GetInt32());
            Assert.Equal(["furniture/_a.nif", "furniture/a.nif", "props/b.nif"], document.RootElement.GetProperty("models").EnumerateObject().Select(m => m.Name));
        }

        [Fact]
        public void Write_IsByteIdenticalForTheSameModelsAndLeavesNoTemporaryFile()
        {
            string path = Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName);
            string other = Path.Combine(MeshesOut, "other.json");

            BehaviorGraphModelIndex.Write(path, Models(("a.nif", ["x.hkx"]), ("b.nif", ["y.hkx"])));
            BehaviorGraphModelIndex.Write(other, Models(("b.nif", ["y.hkx"]), ("a.nif", ["x.hkx"])));

            Assert.Equal(File.ReadAllBytes(path), File.ReadAllBytes(other));
            Assert.Empty(Directory.EnumerateFiles(MeshesOut, "*.tmp"));
        }

        [Fact]
        public void Write_EveryModelHoldsAnArrayOfProjectsEvenWithOneGraphAndTheDocumentUsesLfLineEnds()
        {
            string path = Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName);

            BehaviorGraphModelIndex.Write(path, Models(("furniture/cryopod/cryopod02.nif", ["genericbehaviors/stagescycle/stagescycle.hkx"])));

            Assert.Equal(
                "{\n  \"version\": 1,\n  \"models\": {\n    \"furniture/cryopod/cryopod02.nif\": [\n      \"genericbehaviors/stagescycle/stagescycle.hkx\"\n    ]\n  }\n}",
                File.ReadAllText(path));
        }

        [Fact]
        public void TheStageWritesTheIndexBesideTheConvertedMeshes()
        {
            Stage(@"Furniture\CryoPod\CryoPod02.nif", BehaviorGraphNif.Build(@"GenericBehaviors\StagesCycle\StagesCycle.hkx"));

            var result = HavokAnimationStage.IndexBehaviorGraphModels(StagingRoot, MeshesOut, Ct);

            Assert.Single(result.Models);
            using var document = JsonDocument.Parse(File.ReadAllText(Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName)));
            var projects = document.RootElement.GetProperty("models").GetProperty("furniture/cryopod/cryopod02.nif").EnumerateArray();
            Assert.Equal(["genericbehaviors/stagescycle/stagescycle.hkx"], projects.Select(project => project.GetString()));
        }

        [Fact]
        public void TheStageFailsClearlyWhenTheMeshesAreNotStagedAndWritesNoIndex()
        {
            var thrown = Assert.Throws<DirectoryNotFoundException>(() => HavokAnimationStage.IndexBehaviorGraphModels(StagingRoot, MeshesOut, Ct));

            Assert.Contains("cannot be indexed", thrown.Message, StringComparison.Ordinal);
            Assert.False(File.Exists(Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName)));
        }

        [Fact]
        public void TheStageFailsAndWritesNoIndexWhenEveryStagedNifIsUnreadable()
        {
            Stage(@"a.nif", new byte[300]);
            Stage(@"b.nif", new byte[300]);

            Assert.Throws<InvalidOperationException>(() => HavokAnimationStage.IndexBehaviorGraphModels(StagingRoot, MeshesOut, Ct));

            Assert.False(File.Exists(Path.Combine(MeshesOut, BehaviorGraphModelIndex.FileName)));
        }
    }
}
