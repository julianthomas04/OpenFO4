using AssetConverter;
using AssetConverter.Audio;
using AssetConverter.Pipeline;
using AssetConverter.Progress;
using InstallerTests.Support;
using Xunit;

namespace InstallerTests.Pipeline
{
    /// <summary>
    /// The pipeline's own wiring through <see cref="InstallPipeline.RunAsync"/> with stages that only record what they are asked to do: for each
    /// class of change (one independent group, collision, animations, meshes with their dependents, textures and database, nothing, everything) the
    /// lanes neither hang nor run work the plan does not ask for, each converted group starts from a purged output, and the marker ends up right.
    /// </summary>
    [Collection("Console redirection")]
    public sealed class InstallPipelineWiringTests : IDisposable
    {
        private const string Version = "2.0.0";

        private static readonly GameInputs Inputs = new("en", new string('a', 64));
        private static readonly string[] Always = [nameof(IPipelineStages.InstallGame), nameof(IPipelineStages.ConfigureConverters), nameof(IPipelineStages.CopyGameInis), nameof(IPipelineStages.BakePhysicsCache)];

        private readonly IDisposable _redirectOut;
        private readonly IDisposable _redirectError;
        private readonly StringWriter _errors = new();
        private readonly TempDirectory _root = new();

        public InstallPipelineWiringTests()
        {
            _redirectOut = FlowConsole.RedirectOut(new StringWriter());
            _redirectError = FlowConsole.RedirectError(_errors);
        }

        public void Dispose()
        {
            _redirectOut.Dispose();
            _redirectError.Dispose();
            InstallProgress.Stop();
            _root.Dispose();
        }

        private static CancellationToken Ct => TestContext.Current.CancellationToken;

        private InstallLocations Locations => new(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));

        private string FontSentinel => Path.Combine(Locations.FontsOut, "font.ttf");

        private string AudioSentinel => Path.Combine(Locations.AudioOut, "a.flac");

        private string VideoSentinel => Path.Combine(Locations.VideoOut, "a.mp4");

        private string CollisionSentinel => Path.Combine(Locations.MeshesOut, "a.col.json");

        private string TextureSentinel => Path.Combine(Locations.TexturesOut, "a.dds");

        private string ScriptSentinel => Path.Combine(Locations.ScriptsOut, "a.pex");

        private string TextureMarker => Path.Combine(Locations.StagingRoot, ".Fallout4 - Textures1.ba2.extracted-direct");

        public static TheoryData<string> Changes() => ["audio", "collision", "animations", "meshes", "textures-database", "scripts", "nothing", "everything"];

        private static AssetGroup Group(string id) => AssetGroups.TryFromId(id, out var group) ? group : throw new ArgumentException(id);

        /// <summary>The state of an install whose record lists every group but <paramref name="missing"/> ("nothing": all of them, "everything": no record).</summary>
        private ReconversionPlan InstalledExcept(string missing)
        {
            WriteOutputSentinels();
            if (missing == "everything")
                return ReconversionPlan.ReconvertAll;

            var revisions = AssetGroups.CurrentRevisions.Where(pair => missing == "nothing" || pair.Key != Group(missing)).ToDictionary(pair => pair.Key, pair => pair.Value);
            var installed = new InstalledAssets("1.0.0", revisions, Inputs);
            AssetVersionMarker.Write(Locations.OwnershipMarker, installed);
            return ReconversionPlan.Decide(installed, AssetGroups.CurrentRevisions);
        }

        private void WriteOutputSentinels()
        {
            Locations.CreateOutputDirectories();
            foreach (string sentinel in new[] { FontSentinel, AudioSentinel, VideoSentinel, CollisionSentinel, TextureSentinel, ScriptSentinel, Locations.DatabasePath, TextureMarker })
            {
                Directory.CreateDirectory(Path.GetDirectoryName(sentinel)!);
                File.WriteAllText(sentinel, "old");
            }
        }

        private string[] AudioStamps => [.. AudioLayout.Archives.Select(archive => AudioLayout.MarkerPath(Locations.AudioOut, archive))];

        /// <summary>The state of an install made when the audio group was at revision 1: every other group current, the audio output with the per-archive stamps beside it.</summary>
        private ReconversionPlan InstalledWithAudioAtRevisionOne()
        {
            WriteOutputSentinels();
            foreach (string stamp in AudioStamps) File.WriteAllText(stamp, "old");
            var revisions = AssetGroups.CurrentRevisions.ToDictionary(pair => pair.Key, pair => pair.Key == AssetGroup.Audio ? 1 : pair.Value);
            var installed = new InstalledAssets("1.0.0", revisions, Inputs);
            AssetVersionMarker.Write(Locations.OwnershipMarker, installed);
            return ReconversionPlan.Decide(installed, AssetGroups.CurrentRevisions);
        }
        private InstallPipeline Pipeline(ReconversionPlan plan, IPipelineStages stages)
        {
            var options = new InstallOptions(KeepStaging: true, AssetVersion: Version, Reconversion: plan, GameInputs: Inputs);
            InstallProgress.Start(InstallSteps.Planned(options.KeepStaging, reconversion: plan));
            return new InstallPipeline(Locations, options, MemoryBudget.Unlimited(), stages, Ct);
        }

        private static Task Finishes(InstallPipeline pipeline) => pipeline.RunAsync().WithTimeout();

        private static List<string> ExpectedCalls(ReconversionPlan plan)
        {
            var calls = new List<string>(Always);
            void When(AssetGroup group, params string[] names)
            {
                if (plan.Reconverts(group)) calls.AddRange(names);
            }
            When(AssetGroup.Shaders, nameof(IPipelineStages.TranslateShaders));
            When(AssetGroup.Interface, nameof(IPipelineStages.ExtractInterfaceAssets));
            When(AssetGroup.Audio, nameof(IPipelineStages.ConvertAudio));
            When(AssetGroup.Video, nameof(IPipelineStages.ConvertVideo));
            When(AssetGroup.Meshes, nameof(IPipelineStages.ConvertMeshes));
            When(AssetGroup.Collision, nameof(IPipelineStages.QueueUnobservedCollisionCandidates), nameof(IPipelineStages.ExtractCollision));
            When(AssetGroup.Animations, nameof(IPipelineStages.ConvertAnimations), nameof(IPipelineStages.IndexBehaviorGraphModels));
            When(AssetGroup.TexturesDatabase, nameof(IPipelineStages.OpenAndIndexTextureArchives), nameof(IPipelineStages.CopyGameData), nameof(IPipelineStages.ExtractTextures),
                nameof(IPipelineStages.ExtractColourLuts), nameof(IPipelineStages.BakePalettes), nameof(IPipelineStages.LoadDatabase), nameof(IPipelineStages.ScanLodWater),
                nameof(IPipelineStages.FinalizeDatabase));
            When(AssetGroup.Scripts, nameof(IPipelineStages.InstallScripts));
            if (new[] { AssetGroup.Meshes, AssetGroup.Collision, AssetGroup.Animations, AssetGroup.TexturesDatabase }.Any(plan.Reconverts))
                calls.Add(nameof(IPipelineStages.ExtractMeshArchives));
            return calls;
        }

        private List<AssetGroup> Recorded() => [.. (AssetVersionMarker.Read(Locations.OwnershipMarker)?.Revisions.Keys ?? []).Order()];

        [Theory]
        [MemberData(nameof(Changes))]
        public async Task EachClassOfChangeRunsExactlyTheWorkItNeedsWithoutHangingAndEndsWithEveryGroupRecorded(string change)
        {
            var plan = InstalledExcept(change);
            var stages = new RecordingStages(Locations);

            await Finishes(Pipeline(plan, stages));

            Assert.Equal(ExpectedCalls(plan).Order(), stages.Calls.Distinct().Order());
            var marker = AssetVersionMarker.Read(Locations.OwnershipMarker)!;
            Assert.Equal(AssetGroups.All.Order(), Recorded());
            Assert.Equal(AssetGroups.CurrentRevisions.OrderBy(pair => pair.Key), marker.Revisions.OrderBy(pair => pair.Key));
            Assert.Equal(Version, marker.Version);
            Assert.Equal(Inputs, marker.Inputs);
        }

        [Theory]
        [MemberData(nameof(Changes))]
        public async Task EachConvertedGroupStartsFromAPurgedOutputAndAKeptGroupKeepsIt(string change)
        {
            var plan = InstalledExcept(change);

            await Finishes(Pipeline(plan, new RecordingStages(Locations)));

            Assert.Equal(!plan.Reconverts(AssetGroup.Interface), File.Exists(FontSentinel));
            Assert.Equal(!plan.Reconverts(AssetGroup.Audio), File.Exists(AudioSentinel));
            Assert.Equal(!plan.Reconverts(AssetGroup.Video), File.Exists(VideoSentinel));
            Assert.Equal(!plan.Reconverts(AssetGroup.Collision), File.Exists(CollisionSentinel));
            Assert.Equal(!plan.Reconverts(AssetGroup.TexturesDatabase), File.Exists(TextureSentinel));
            Assert.Equal(!plan.Reconverts(AssetGroup.TexturesDatabase), File.Exists(Locations.DatabasePath));
            Assert.Equal(!plan.Reconverts(AssetGroup.TexturesDatabase), File.Exists(TextureMarker));
            Assert.Equal(!plan.Reconverts(AssetGroup.Scripts), File.Exists(ScriptSentinel));
        }

        [Fact]
        public async Task AnInstallWithAudioAtRevisionOneConvertsOnlyTheAudioFromAPurgedOutputAndIsRecordedAtRevisionTwo()
        {
            var plan = InstalledWithAudioAtRevisionOne();
            var stages = new RecordingStages(Locations);
            bool audioOutputGoneAtTheConversion = false, stampsGoneAtTheConversion = false;
            stages.OnCall(nameof(IPipelineStages.ConvertAudio), () =>
            {
                audioOutputGoneAtTheConversion = !File.Exists(AudioSentinel);
                stampsGoneAtTheConversion = AudioStamps.All(stamp => !File.Exists(stamp));
            });

            await Finishes(Pipeline(plan, stages));

            Assert.Equal([AssetGroup.Audio], plan.Reconverted);
            Assert.Equal(Always.Append(nameof(IPipelineStages.ConvertAudio)).Order(), stages.Calls.Distinct().Order());
            Assert.True(audioOutputGoneAtTheConversion);
            Assert.True(stampsGoneAtTheConversion);
            Assert.All(new[] { FontSentinel, VideoSentinel, CollisionSentinel, TextureSentinel, ScriptSentinel, Locations.DatabasePath, TextureMarker }, kept => Assert.True(File.Exists(kept), kept));
            Assert.Equal(2, AssetGroups.CurrentRevisions[AssetGroup.Audio]);
            var marker = AssetVersionMarker.Read(Locations.OwnershipMarker)!;
            Assert.Equal(AssetGroups.CurrentRevisions.OrderBy(pair => pair.Key), marker.Revisions.OrderBy(pair => pair.Key));
            Assert.Equal(2, marker.Revisions[AssetGroup.Audio]);
        }
        [Fact]
        public async Task TheTextureIndexAndTheInterfacePlanSeeAPurgedOutput()
        {
            var plan = InstalledExcept("everything");
            var stages = new RecordingStages(Locations);
            bool markerGoneAtTheIndex = false, fontsGoneAtThePlan = false;
            stages.OnCall(nameof(IPipelineStages.OpenAndIndexTextureArchives), () => markerGoneAtTheIndex = !File.Exists(TextureMarker));
            stages.OnCall(nameof(IPipelineStages.ExtractInterfaceAssets), () => fontsGoneAtThePlan = !File.Exists(FontSentinel));

            await Finishes(Pipeline(plan, stages));

            Assert.True(markerGoneAtTheIndex);
            Assert.True(fontsGoneAtThePlan);
        }

        [Fact]
        public async Task AFailedMeshConversionFailsTheRunPromptlyAndLeavesTheGroupsItWithdrewOutOfTheMarker()
        {
            var plan = InstalledExcept("meshes");
            var stages = new RecordingStages(Locations);
            var failure = new InvalidOperationException("the NIF conversion failed");
            stages.OnCall(nameof(IPipelineStages.ConvertMeshes), () => throw failure);

            var thrown = await Assert.ThrowsAsync<InvalidOperationException>(() => Finishes(Pipeline(plan, stages)));

            Assert.Same(failure, thrown);
            var recorded = Recorded();
            Assert.DoesNotContain(AssetGroup.Meshes, recorded);
            Assert.DoesNotContain(AssetGroup.Animations, recorded);
            Assert.DoesNotContain(AssetGroup.TexturesDatabase, recorded);
            Assert.Contains(AssetGroup.Shaders, recorded);
        }

        [Fact]
        public async Task AFailedScriptInstallFailsTheRunAndLeavesOnlyTheScriptsGroupOutOfTheMarker()
        {
            var plan = InstalledExcept("scripts");
            var stages = new RecordingStages(Locations);
            var failure = new InvalidOperationException("the script tables could not be written");
            stages.OnCall(nameof(IPipelineStages.InstallScripts), () => throw failure);

            var thrown = await Assert.ThrowsAsync<InvalidOperationException>(() => Finishes(Pipeline(plan, stages)));

            Assert.Same(failure, thrown);
            Assert.Equal(AssetGroups.All.Where(group => group != AssetGroup.Scripts).Order(), Recorded());
        }

        [Fact]
        public async Task ThePhysicsCacheBakeWaitsForTheScriptTables()
        {
            var plan = InstalledExcept("scripts");
            var stages = new RecordingStages(Locations);
            using var bakeStarted = new ManualResetEventSlim();
            bool scriptsDone = false, scriptsDoneAtTheBake = false;
            // A bake that does not wait would start while the script install still holds on, which ends the hold early; a bake that waits is
            // never seen by it, so the hold runs out.
            stages.OnCall(nameof(IPipelineStages.InstallScripts), () =>
            {
                bakeStarted.Wait(TimeSpan.FromMilliseconds(500), Ct);
                scriptsDone = true;
            });
            stages.OnCall(nameof(IPipelineStages.BakePhysicsCache), () =>
            {
                scriptsDoneAtTheBake = scriptsDone;
                bakeStarted.Set();
            });

            await Finishes(Pipeline(plan, stages));

            Assert.True(scriptsDoneAtTheBake);
        }

        [Fact]
        public async Task TheModelIndexWaitsForTheMeshExtractionToEndWhileTheAnimationUnitsDoNot()
        {
            var plan = InstalledExcept("animations");
            var stages = new RecordingStages(Locations);
            bool extractionEnded = false, indexedAfterExtraction = false;
            stages.MeshExtractionTail = () =>
            {
                Assert.True(SpinWait.SpinUntil(() => stages.Calls.Contains(nameof(IPipelineStages.ConvertAnimations)), TimeSpan.FromSeconds(30)));
                SpinWait.SpinUntil(() => stages.Calls.Contains(nameof(IPipelineStages.IndexBehaviorGraphModels)), TimeSpan.FromMilliseconds(300));
                Volatile.Write(ref extractionEnded, true);
            };
            stages.OnCall(nameof(IPipelineStages.IndexBehaviorGraphModels), () => indexedAfterExtraction = Volatile.Read(ref extractionEnded));

            await Finishes(Pipeline(plan, stages));

            Assert.True(indexedAfterExtraction);
        }

        [Fact]
        public async Task TheAnimationsGroupIsRecordedOnlyOnceTheModelIndexIsWritten()
        {
            var plan = InstalledExcept("animations");
            var stages = new RecordingStages(Locations);
            bool recordedWhileIndexing = true;
            stages.OnCall(nameof(IPipelineStages.IndexBehaviorGraphModels), () => recordedWhileIndexing = Recorded().Contains(AssetGroup.Animations));

            await Finishes(Pipeline(plan, stages));

            Assert.False(recordedWhileIndexing);
            Assert.Contains(AssetGroup.Animations, Recorded());
        }

        [Fact]
        public async Task AFailedModelIndexFailsTheRunAndLeavesTheAnimationsGroupOutOfTheMarker()
        {
            var plan = InstalledExcept("animations");
            var stages = new RecordingStages(Locations);
            var failure = new DirectoryNotFoundException("the staged meshes are gone");
            stages.OnCall(nameof(IPipelineStages.IndexBehaviorGraphModels), () => throw failure);

            var thrown = await Assert.ThrowsAsync<DirectoryNotFoundException>(() => Finishes(Pipeline(plan, stages)));

            Assert.Same(failure, thrown);
            Assert.DoesNotContain(AssetGroup.Animations, Recorded());
            Assert.Contains(AssetGroup.Shaders, Recorded());
        }

        [Fact]
        public async Task AMeshArchiveThatDidNotExtractCleanlyLeavesEveryGroupThatReadItUnrecordedAndTheRunStillFinishes()
        {
            var plan = InstalledExcept("meshes");
            var stages = new RecordingStages(Locations) { MeshArchivesExtractCleanly = false };

            await Finishes(Pipeline(plan, stages));

            Assert.Equal(AssetGroups.All.Where(group => group is not (AssetGroup.Meshes or AssetGroup.Animations or AssetGroup.TexturesDatabase)).Order(), Recorded());
            Assert.Contains("the 'meshes' asset group is not recorded as complete", _errors.ToString(), StringComparison.Ordinal);
        }

        [Fact]
        public async Task AFailedMeshExtractionForCollisionAloneWithholdsOnlyCollision()
        {
            var plan = InstalledExcept("collision");
            var stages = new RecordingStages(Locations) { MeshArchivesExtractCleanly = false };

            await Finishes(Pipeline(plan, stages));

            Assert.Equal(AssetGroups.All.Where(group => group != AssetGroup.Collision).Order(), Recorded());
        }

        [Fact]
        public async Task ATextureArchiveThatDidNotExtractCleanlyLeavesTexturesAndDatabaseUnrecorded()
        {
            var plan = InstalledExcept("textures-database");
            var stages = new RecordingStages(Locations) { TexturesExtractCleanly = false };

            await Finishes(Pipeline(plan, stages));

            Assert.Equal(AssetGroups.All.Where(group => group != AssetGroup.TexturesDatabase).Order(), Recorded());
            Assert.Contains("the 'textures-database' asset group is not recorded as complete", _errors.ToString(), StringComparison.Ordinal);
        }

        [Theory]
        [MemberData(nameof(Changes))]
        public async Task ThePhysicsCacheIsBakedOnceAfterTheGameAndEveryLaneItReadsWhateverTheRunConverted(string change)
        {
            var plan = InstalledExcept(change);
            var stages = new RecordingStages(Locations);

            await Finishes(Pipeline(plan, stages));

            var calls = stages.Calls.ToList();
            int bake = calls.IndexOf(nameof(IPipelineStages.BakePhysicsCache));
            Assert.Equal(1, calls.Count(call => call == nameof(IPipelineStages.BakePhysicsCache)));
            Assert.True(calls.IndexOf(nameof(IPipelineStages.InstallGame)) < bake);
            string[] read = [nameof(IPipelineStages.ConvertMeshes), nameof(IPipelineStages.ExtractCollision), nameof(IPipelineStages.FinalizeDatabase)];
            Assert.All(read.Where(calls.Contains), name => Assert.True(calls.LastIndexOf(name) < bake, $"{name} must come before the bake"));
        }

        [Theory]
        [InlineData("meshes", nameof(IPipelineStages.ConvertMeshes))]
        [InlineData("collision", nameof(IPipelineStages.ExtractCollision))]
        [InlineData("textures-database", nameof(IPipelineStages.FinalizeDatabase))]
        public async Task ThePhysicsCacheWaitsForALaneItReadsThatIsStillWorking(string change, string slowStage)
        {
            var plan = InstalledExcept(change);
            var stages = new RecordingStages(Locations);
            using var release = new ManualResetEventSlim();
            bool slowStageEnded = false, bakedAfterIt = false;
            stages.OnCall(slowStage, () =>
            {
                release.Wait(Ct);
                Volatile.Write(ref slowStageEnded, true);
            });
            stages.OnCall(nameof(IPipelineStages.BakePhysicsCache), () => bakedAfterIt = Volatile.Read(ref slowStageEnded));

            var run = Finishes(Pipeline(plan, stages));
            Assert.True(SpinWait.SpinUntil(() => stages.Calls.Contains(slowStage), TimeSpan.FromSeconds(30)));
            Assert.DoesNotContain(nameof(IPipelineStages.BakePhysicsCache), stages.Calls);
            release.Set();
            await run;

            Assert.True(bakedAfterIt);
        }

        [Theory]
        [InlineData("meshes", nameof(IPipelineStages.ConvertMeshes))]
        [InlineData("collision", nameof(IPipelineStages.ExtractCollision))]
        [InlineData("textures-database", nameof(IPipelineStages.FinalizeDatabase))]
        public async Task ThePhysicsCacheIsNeverBakedWhenALaneItReadsFails(string change, string failingStage)
        {
            var plan = InstalledExcept(change);
            var stages = new RecordingStages(Locations);
            stages.OnCall(failingStage, () => throw new InvalidOperationException("a lane failed"));

            await Assert.ThrowsAsync<InvalidOperationException>(() => Finishes(Pipeline(plan, stages)));

            Assert.DoesNotContain(nameof(IPipelineStages.BakePhysicsCache), stages.Calls);
        }

        [Fact]
        public async Task TheLaneOfTheMeshesBeingCancelledMeansTheBakeNeverRuns()
        {
            var plan = InstalledExcept("meshes");
            var stages = new RecordingStages(Locations);
            stages.OnCall(nameof(IPipelineStages.ConvertMeshes), () => throw new OperationCanceledException());

            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => Finishes(Pipeline(plan, stages)));

            Assert.DoesNotContain(nameof(IPipelineStages.BakePhysicsCache), stages.Calls);
        }

        [Fact]
        public async Task AFailedBakeOfThePhysicsCacheFailsTheRunWithItsException()
        {
            var plan = InstalledExcept("nothing");
            var stages = new RecordingStages(Locations);
            var failure = new InvalidOperationException("the bake failed");
            stages.OnCall(nameof(IPipelineStages.BakePhysicsCache), () => throw failure);

            var thrown = await Assert.ThrowsAsync<InvalidOperationException>(() => Finishes(Pipeline(plan, stages)));

            Assert.Same(failure, thrown);
        }

        [Fact]
        public async Task AFailedGameCopyLeavesTheMarkerAsItWasBeforeAnythingIsWithdrawn()
        {
            var plan = InstalledExcept("meshes");
            string before = File.ReadAllText(Locations.OwnershipMarker);
            var stages = new RecordingStages(Locations);
            stages.OnCall(nameof(IPipelineStages.InstallGame), () => throw new IOException("the game is running"));

            await Assert.ThrowsAsync<IOException>(() => Finishes(Pipeline(plan, stages)));

            Assert.Equal(before, File.ReadAllText(Locations.OwnershipMarker));
        }
    }
}
