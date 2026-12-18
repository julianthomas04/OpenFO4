using System.Text.Json;
using AssetConverter;
using AssetConverter.Havok;
using AssetConverter.Pipeline;
using Xunit;

namespace InstallerTests.Havok
{
    // The stage hook: behavior, character and project files live outside the unit's Animations folder.
    public class HavokCreatureBehaviorTests
    {
        private static CancellationToken Ct => TestContext.Current.CancellationToken;

        private static byte[] BehaviorFile()
        {
            var builder = new HkbBuilder();
            int graph = builder.Graph(["E0"], []);
            builder.SetRoot(graph, builder.Node("BSBehaviorGraphSwapGenerator", 0xA0, "Swap"));
            return builder.Build();
        }

        private static byte[] CharacterFile() =>
            CharacterBuilder().Build();

        private static HkbBuilder CharacterBuilder()
        {
            var builder = new HkbBuilder();
            builder.Character("Dog", "Behaviors\\Root.hkx", [], [], []);
            return builder;
        }

        private static byte[] ProjectFile()
        {
            var builder = new HkbBuilder();
            builder.Project(["Characters\\Dog.hkx"], []);
            return builder.Build();
        }

        private static CreatureFixture FixtureWithBehaviorFiles() =>
            new CreatureFixture().WithSkeleton().WithRenderSkeleton().WithClip("Idle.hkx")
                .WithSourceFile("Behaviors/Root.hkx", BehaviorFile())
                .WithSourceFile("Behaviors/Wrapping/Sneak.hkx", BehaviorFile())
                .WithSourceFile("Characters/Dog.hkx", CharacterFile())
                .WithSourceFile("Dog.hkx", ProjectFile());

        [Fact]
        public void Convert_BehaviorCharacterAndProjectFilesOutsideAnimations_AreWrittenAsJsonAtTheMirroredPaths()
        {
            using var fx = FixtureWithBehaviorFiles();

            var report = fx.Convert(ct: Ct);

            Assert.Equal((4, 0), (report.Behaviors.Converted, report.Behaviors.Failed));
            Assert.Empty(report.Errors);
            foreach (string expected in new[] { "Behaviors/Root.behavior.json", "Behaviors/Wrapping/Sneak.behavior.json", "Characters/Dog.character.json", "Dog.project.json" })
                Assert.True(File.Exists(Path.Combine(fx.CreatureUnitOutput, expected)), expected);
            using var behavior = JsonDocument.Parse(File.ReadAllText(Path.Combine(fx.CreatureUnitOutput, "Behaviors", "Root.behavior.json")));
            Assert.Equal("Behaviors/Root.hkx", behavior.RootElement.GetProperty("file").GetString());
            Assert.Equal(1, report.ClipsOk);
        }

        [Fact]
        public void Convert_WritesLfLineEndingsAndLeavesNoTemporaryFile()
        {
            using var fx = FixtureWithBehaviorFiles();

            fx.Convert(ct: Ct);

            string output = Path.Combine(fx.CreatureUnitOutput, "Behaviors", "Root.behavior.json");
            string text = File.ReadAllText(output);
            Assert.Contains('\n', text);
            Assert.DoesNotContain('\r', text);
            Assert.Empty(Directory.EnumerateFiles(fx.CreatureUnitOutput, "*.tmp", SearchOption.AllDirectories));
        }

        [Fact]
        public void Stage_SummarizesBehaviorFilesAndOtherHavokFilesAcrossTheUnits()
        {
            using var fx = new CreatureFixture(stageLayout: true).WithSkeleton(ragdollFirst: false).WithRenderSkeleton()
                .WithSourceFile("Behaviors/Root.hkx", BehaviorFile()).WithSourceFile("Other.hkx", NonBehaviorFile());

            var summary = HavokAnimationStage.Convert(fx.StagingRoot, fx.MeshesOut, MemoryBudget.Unlimited(), Ct);

            Assert.Equal((1, 0, 1), (summary.BehaviorsConverted, summary.BehaviorsFailed, summary.NonBehaviorFiles));
        }

        [Fact]
        public void Convert_SumsTheOpaqueClassCountsOfAllFilesAndRaisesNoDataWarning()
        {
            using var fx = new CreatureFixture().WithSkeleton(ragdollFirst: false).WithRenderSkeleton()
                .WithSourceFile("Behaviors/A.hkx", OpaqueBehaviorFile()).WithSourceFile("Behaviors/B.hkx", OpaqueBehaviorFile());

            var report = fx.Convert(ct: Ct);

            Assert.Equal(2, report.Behaviors.UnsupportedClasses["hkbMadeUpGenerator"]);
            Assert.Empty(report.Behaviors.Warnings);
        }

        private static byte[] NonBehaviorFile()
        {
            var builder = new HkbBuilder();
            builder.RootVariant("hkaAnimationContainer", 0x40);
            return builder.Build();
        }

        private static byte[] OpaqueBehaviorFile()
        {
            var builder = new HkbBuilder();
            int graph = builder.Graph(["E0"], []);
            builder.SetRoot(graph, builder.Node("hkbMadeUpGenerator", 0x90, "Unknown"));
            return builder.Build();
        }

        [Fact]
        public void Convert_ABadBehaviorFile_IsReportedAndTheOtherFilesAndTheClipsStillConvert()
        {
            using var fx = FixtureWithBehaviorFiles().WithSourceFile("Behaviors/Broken.hkx", new byte[200]);

            var report = fx.Convert(ct: Ct);

            Assert.Equal((4, 1), (report.Behaviors.Converted, report.Behaviors.Failed));
            Assert.Contains("Behaviors/Broken.hkx", Assert.Single(report.Errors), StringComparison.Ordinal);
            Assert.False(File.Exists(Path.Combine(fx.CreatureUnitOutput, "Behaviors", "Broken.behavior.json")));
            Assert.Equal(1, report.ClipsOk);
        }

        [Fact]
        public void Convert_AFileWithoutBehaviorData_IsCountedAndNotWritten()
        {
            using var fx = new CreatureFixture().WithSkeleton(ragdollFirst: false).WithRenderSkeleton()
                .WithSourceFile("Other.hkx", NonBehaviorFile());

            var report = fx.Convert(ct: Ct);

            Assert.Equal((0, 0, 1), (report.Behaviors.Converted, report.Behaviors.Failed, report.Behaviors.NotBehaviorFiles));

            Assert.Empty(report.Errors);
            Assert.All(Directory.EnumerateFiles(fx.CreatureUnitOutput, "*.json", SearchOption.AllDirectories),
                path => Assert.EndsWith("skeleton.anims.json", path, StringComparison.Ordinal));
        }

        [Fact]
        public void Convert_RemovesStaleBehaviorOutputsButKeepsOtherFiles()
        {
            using var fx = new CreatureFixture().WithSkeleton(ragdollFirst: false).WithRenderSkeleton();
            string unitOutput = fx.CreatureUnitOutput;
            Directory.CreateDirectory(Path.Combine(unitOutput, "Behaviors", "Sub"));
            Directory.CreateDirectory(Path.Combine(unitOutput, "Characters"));
            Directory.CreateDirectory(Path.Combine(unitOutput, "Nested", "CharacterAssets"));
            string[] stale =
            [
                "Behaviors/Old.behavior.json", "Behaviors/Sub/Old.behavior.json", "Characters/Old.character.json", "Old.project.json",
                "Behaviors/Crashed.behavior.json.tmp", "Characters/Crashed.character.json.tmp", "Crashed.project.json.tmp",
            ];
            string[] kept = ["Behaviors/notes.json", "Behaviors/notes.json.tmp", "Nested/Other.project.json"];
            foreach (string path in stale.Concat(kept))
                File.WriteAllText(Path.Combine(unitOutput, path), "{}");
            File.WriteAllText(Path.Combine(fx.CreatureOutput, "skeleton.anims.json.tmp"), "{}");

            fx.Convert(ct: Ct);

            Assert.All(stale, path => Assert.False(File.Exists(Path.Combine(unitOutput, path)), path));
            Assert.False(File.Exists(Path.Combine(fx.CreatureOutput, "skeleton.anims.json.tmp")));
            Assert.All(kept, path => Assert.True(File.Exists(Path.Combine(unitOutput, path)), path));
        }

        [Fact]
        public void Convert_AWriteThatFails_LeavesTheExistingOutputIntactAndNoTemporaryFile()
        {
            using var fx = FixtureWithBehaviorFiles();
            string output = Path.Combine(fx.CreatureUnitOutput, "Behaviors", "Root.behavior.json");
            Directory.CreateDirectory(Path.GetDirectoryName(output)!);
            File.WriteAllText(output, "{\"previous\":true}");
            Directory.CreateDirectory(output + AtomicPublish.TemporarySuffix);

            var report = HavokBehaviorUnitConverter.Convert(fx.Unit(), HkbConvert.Bones, Ct);

            Assert.Equal("{\"previous\":true}", File.ReadAllText(output));
            Assert.Contains(report.Errors, error => error.StartsWith("Behaviors/Root.hkx", StringComparison.Ordinal));
            Assert.Equal(3, report.Converted);
        }

        [Fact]
        public void Convert_StaleBehaviorOutputsAreRemovedEvenWhenTheUnitFails()
        {
            using var fx = new CreatureFixture().WithSkeleton();
            Directory.CreateDirectory(Path.Combine(fx.CreatureUnitOutput, "Behaviors"));
            string stale = Path.Combine(fx.CreatureUnitOutput, "Behaviors", "Old.behavior.json");
            File.WriteAllText(stale, "{}");

            Assert.Throws<HavokRenderSkeletonMissingException>(() => fx.Convert(ct: Ct));

            Assert.False(File.Exists(stale));
        }

        [Fact]
        public void Convert_AdditiveClips_AreListedInTheIndexOfTheirPack()
        {
            using var fx = new CreatureFixture().WithSkeleton(ragdollFirst: false).WithRenderSkeleton()
                .WithClip("Idle.hkx").WithClip("RecoilAdd.hkx", blendHint: 2).WithClip("FireAdd.hkx", blendHint: 1);

            fx.Convert(ct: Ct);

            using var index = JsonDocument.Parse(File.ReadAllText(Path.Combine(fx.CreatureOutput, "skeleton.anims.json")));
            var pack = Assert.Single(index.RootElement.GetProperty("packs").EnumerateArray());
            Assert.Equal(["FireAdd", "Idle", "RecoilAdd"], pack.GetProperty("clips").EnumerateArray().Select(c => c.GetString()));
            Assert.Equal(["FireAdd", "RecoilAdd"], pack.GetProperty("additiveClips").EnumerateArray().Select(c => c.GetString()));
        }

        [Fact]
        public void Convert_EveryClipGetsABlendHintInTheIndexParallelToTheClipList()
        {
            using var fx = new CreatureFixture().WithSkeleton(ragdollFirst: false).WithRenderSkeleton()
                .WithClip("Idle.hkx").WithClip("Old.hkx", blendHint: 1).WithClip("New.hkx", blendHint: 2);

            fx.Convert(ct: Ct);

            using var index = JsonDocument.Parse(File.ReadAllText(Path.Combine(fx.CreatureOutput, "skeleton.anims.json")));
            var pack = Assert.Single(index.RootElement.GetProperty("packs").EnumerateArray());
            var clips = pack.GetProperty("clips").EnumerateArray().Select(c => c.GetString()!).ToList();
            var clipHints = pack.GetProperty("clipBlendHints").EnumerateArray().Select(h => h.GetString()!).ToList();
            Assert.Equal(clips.Count, clipHints.Count);
            var hints = clips.Zip(clipHints).ToDictionary(pair => pair.First, pair => pair.Second);
            Assert.Equal(
                new Dictionary<string, string> { ["Idle"] = "normal", ["New"] = "additive", ["Old"] = "additiveDeprecated" }, hints);
        }

        [Fact]
        public void Discover_GivesAFoundUnitItsBehaviorSourceAndOutputFolders()
        {
            using var fx = new CreatureFixture().WithSkeleton();

            var unit = fx.Unit();

            Assert.Equal(fx.CreatureSource, unit.BehaviorSourceDir);
            Assert.Equal(fx.CreatureUnitOutput, unit.BehaviorOutputDir);
        }

        [Fact]
        public void Discover_OverrideUnits_ConvertNoBehaviorFiles()
        {
            using var fx = new CreatureFixture();
            Directory.CreateDirectory(Path.Combine(fx.Source, "Turret", "Animations", "Mounted"));

            var unit = Assert.Single(HavokSkeletonUnits.Discover(fx.Source, fx.Output));

            Assert.Equal("Turret/Mounted", unit.Label);
            Assert.Null(unit.BehaviorSourceDir);
            Assert.Null(unit.BehaviorOutputDir);
        }
    }
}
