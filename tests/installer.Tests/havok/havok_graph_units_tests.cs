using AssetConverter;
using AssetConverter.Havok;
using AssetConverter.Pipeline;
using AssetConverter.Progress;
using Xunit;

namespace InstallerTests.Havok
{
    /// <summary>The units that are only a behavior graph (furniture, generic behavior sets): found outside Actors, converted without a skeleton.</summary>
    [Collection("Console redirection")]
    public sealed class HavokGraphUnitsTests : IDisposable
    {
        private static CancellationToken Ct => TestContext.Current.CancellationToken;

        private readonly CreatureFixture _fx = new(stageLayout: true);

        public HavokGraphUnitsTests() => InstallProgress.Start([new StepDefinition(InstallSteps.ConvertAnimations)]);

        private string StagedMeshes => Path.Combine(_fx.StagingRoot, "Meshes");

        public void Dispose()
        {
            InstallProgress.Stop();
            _fx.Dispose();
        }

        private void Stage(string relative, byte[] bytes)
        {
            string path = Path.Combine(StagedMeshes, relative);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllBytes(path, bytes);
        }

        private void StagePodUnit(string folder, string project)
        {
            Stage($@"{folder}\{project}.hkx", HkbSampleFiles.Project(project));
            Stage($@"{folder}\Behaviors\Behavior.hkx", HkbSampleFiles.Behavior());
            Stage($@"{folder}\Characters\{project}.hkx", HkbSampleFiles.Character(project));
        }

        private List<HavokGraphUnit> Discover() => HavokGraphUnits.Discover(StagedMeshes, _fx.MeshesOut);

        [Fact]
        public void Discover_FindsEveryFolderWithBehaviorsAndAProjectFileOutsideActorsInLabelOrder()
        {
            StagePodUnit(@"GenericBehaviors\StagesCycle", "StagesCycle");
            StagePodUnit(@"Furniture\CryoPod", "CryoPod01");

            var units = Discover();

            Assert.Equal(["Furniture/CryoPod", "GenericBehaviors/StagesCycle"], units.Select(u => u.Label));
            var pod = units[0];
            Assert.Equal(Path.Combine(StagedMeshes, "Furniture", "CryoPod"), pod.SourceDir);
            Assert.Equal(Path.Combine(_fx.MeshesOut, "Furniture", "CryoPod"), pod.OutputDir);
        }

        [Fact]
        public void Discover_LeavesOutTheCreatureFoldersFoldersWithoutBehaviorsAndBehaviorsWithoutAProjectFile()
        {
            Stage(@"Actors\Dog\Dog.hkx", HkbSampleFiles.Project("Dog"));
            Stage(@"Actors\Dog\Behaviors\Root.hkx", HkbSampleFiles.Behavior());
            Stage(@"actors\Cat\Cat.hkx", HkbSampleFiles.Project("Cat"));
            Stage(@"actors\Cat\Behaviors\Root.hkx", HkbSampleFiles.Behavior());
            Stage(@"Props\Loose\Alone.hkx", HkbSampleFiles.Project("Alone"));
            Stage(@"Furniture\NoProject\Behaviors\Behavior.hkx", HkbSampleFiles.Behavior());

            Assert.Empty(Discover());
        }

        [Fact]
        public void Discover_WithoutAStagedMeshesFolderFindsNothing()
        {
            Assert.Empty(Discover());
        }

        [Fact]
        public void Convert_WritesTheProjectCharacterAndBehaviorJsonAtThePathMirroredBelowTheMeshes()
        {
            StagePodUnit(@"Furniture\CryoPod", "CryoPod01");
            var unit = Assert.Single(Discover());

            var report = HavokGraphUnits.Convert(unit, Ct);

            Assert.Equal((3, 0, 0), (report.Converted, report.Failed, report.NotBehaviorFiles));
            Assert.Empty(report.Errors);
            string output = Path.Combine(_fx.MeshesOut, "Furniture", "CryoPod");
            foreach (string expected in new[] { "CryoPod01.project.json", "Behaviors/Behavior.behavior.json", "Characters/CryoPod01.character.json" })
                Assert.True(File.Exists(Path.Combine(output, expected)), expected);
        }

        [Fact]
        public void Convert_RemovesTheOutputAnEarlierRunLeftThatNoLongerConvertsAndKeepsOtherFiles()
        {
            StagePodUnit(@"Furniture\CryoPod", "CryoPod01");
            string output = Path.Combine(_fx.MeshesOut, "Furniture", "CryoPod");
            Directory.CreateDirectory(Path.Combine(output, "Behaviors"));
            string stale = Path.Combine(output, "Behaviors", "Old.behavior.json");
            string kept = Path.Combine(output, "CryoPod01.glb");
            File.WriteAllText(stale, "{}");
            File.WriteAllText(kept, "glb");

            HavokGraphUnits.Convert(Assert.Single(Discover()), Ct);

            Assert.False(File.Exists(stale));
            Assert.True(File.Exists(kept));
        }

        [Fact]
        public void Convert_ABrokenBehaviorFileIsReportedAndTheRestOfTheUnitStillConverts()
        {
            StagePodUnit(@"Furniture\CryoPod", "CryoPod01");
            Stage(@"Furniture\CryoPod\Behaviors\Broken.hkx", new byte[200]);

            var report = HavokGraphUnits.Convert(Assert.Single(Discover()), Ct);

            Assert.Equal((3, 1), (report.Converted, report.Failed));
            Assert.Contains("Behaviors/Broken.hkx", Assert.Single(report.Errors), StringComparison.Ordinal);
        }

        [Fact]
        public void TheStageConvertsGraphUnitsNextToTheCreatureUnitsAndLeavesTheCreatureFolderToTheCreatureConversion()
        {
            _fx.WithSkeleton(ragdollFirst: false).WithRenderSkeleton().WithClip("Idle.hkx")
                .WithSourceFile("Behaviors/Root.hkx", HkbSampleFiles.Behavior());
            StagePodUnit(@"Furniture\CryoPod", "CryoPod01");

            var summary = HavokAnimationStage.Convert(_fx.StagingRoot, _fx.MeshesOut, MemoryBudget.Unlimited(), Ct);

            Assert.Equal((1, 1), (summary.Creatures, summary.GraphUnits));
            Assert.Equal((4, 0), (summary.BehaviorsConverted, summary.BehaviorsFailed));
            Assert.True(File.Exists(Path.Combine(_fx.MeshesOut, "Furniture", "CryoPod", "CryoPod01.project.json")));
            Assert.True(File.Exists(Path.Combine(_fx.MeshesOut, "Actors", "Dog", "Behaviors", "Root.behavior.json")));
            Assert.False(Directory.Exists(Path.Combine(_fx.MeshesOut, "Actors", "Actors")));
        }

        [Fact]
        public void TheIndexedProjectPathResolvesToTheWrittenProjectJsonWhenComparedIgnoringCaseBecauseTheOutputKeepsTheArchiveCasing()
        {
            StagePodUnit(@"Furniture\CryoPod", "CryoPod01");
            Stage(@"Furniture\CryoPod\CryoPod02.nif", BehaviorGraphNif.Build(@"furniture\cryopod\CRYOPOD01.hkx"));

            HavokAnimationStage.Convert(_fx.StagingRoot, _fx.MeshesOut, MemoryBudget.Unlimited(), Ct);
            var index = HavokAnimationStage.IndexBehaviorGraphModels(_fx.StagingRoot, _fx.MeshesOut, Ct);

            string project = Assert.Single(index.Models["furniture/cryopod/cryopod02.nif"]);
            string converted = project[..^".hkx".Length] + ".project.json";
            var written = Directory.EnumerateFiles(_fx.MeshesOut, "*.project.json", SearchOption.AllDirectories)
                .Select(path => Path.GetRelativePath(_fx.MeshesOut, path).Replace('\\', '/')).ToList();
            Assert.DoesNotContain(converted, written, StringComparer.Ordinal);
            Assert.Contains(converted, written, StringComparer.OrdinalIgnoreCase);
        }

        [Fact]
        public void TheStageConvertsGraphUnitsEvenWhenNoCreatureIsStaged()
        {
            StagePodUnit(@"GenericBehaviors\StagesCycle", "StagesCycle");

            var summary = HavokAnimationStage.Convert(_fx.StagingRoot, _fx.MeshesOut, MemoryBudget.Unlimited(), Ct);

            Assert.Equal((0, 1, 3), (summary.Creatures, summary.GraphUnits, summary.BehaviorsConverted));
            Assert.True(File.Exists(Path.Combine(_fx.MeshesOut, "GenericBehaviors", "StagesCycle", "StagesCycle.project.json")));
        }
    }
}
