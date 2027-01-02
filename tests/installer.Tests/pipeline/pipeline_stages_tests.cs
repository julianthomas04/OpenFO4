using AssetConverter;
using AssetConverter.Audio;
using AssetConverter.Pipeline;
using AssetConverter.Progress;
using Dapper;
using InstallerTests.Archives;
using InstallerTests.Support;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests.Pipeline
{
    // Drives the process-wide InstallProgress, so it runs serially with the other tests that use it.
    [Collection("Console redirection")]
    public sealed class PipelineStagesTests : IDisposable
    {
        private readonly InstallerTests.TempDirectory _root = new();

        public PipelineStagesTests() => InstallProgress.Start([new StepDefinition(InstallSteps.ExtractInterface)]);

        public void Dispose()
        {
            InstallProgress.Stop();
            _root.Dispose();
        }

        private InstallLocations Locations => new(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"), Path.Combine(_root.Path, "settings"));

        [Fact]
        public void FinalizeDatabaseIncludesRealVoiceStep()
        {
            IReadOnlyList<string>? observed = null;
            var sentinel = new InvalidOperationException("synthetic observer stop");
            var water = new LodWaterHeights(new Dictionary<LodWaterCell, double>(),
                new LodWaterReport(0, 0, 0, 0, 0, new Dictionary<string, int>()));
            var stages = new PipelineStages(Locations, MemoryBudget.Unlimited(), new CancellationToken(true),
                finalizationObserver: steps => { observed = steps; throw sentinel; },
                drainLateBakes: _ => 0, lodWater: water);

            var thrown = Assert.Throws<InvalidOperationException>(() => stages.FinalizeDatabase(Task.CompletedTask));
            Assert.Same(sentinel, thrown);
            Assert.NotNull(observed);
            Assert.Equal(1, observed.Count(step => step == "voice files"));
            int voice = observed.ToList().IndexOf("voice files");
            Assert.True(voice > 0);
            Assert.True(voice < observed.Count - 1);
            Assert.Equal("sound file loops", observed[voice - 1]);
            Assert.Equal("model path normalization", observed[voice + 1]);
        }

        [Fact]
        public void FinalizeDatabaseWritesVoiceRows()
        {
            Directory.CreateDirectory(Locations.GameDataDirectory);
            Directory.CreateDirectory(Locations.DataOut);
            foreach (string name in new[] { "Fallout4 - Meshes.ba2", "Fallout4 - MeshesExtra.ba2" })
                File.WriteAllBytes(Path.Combine(Locations.GameDataDirectory, name), Ba2Builder.Gnrl([]));
            foreach (string name in AudioLayout.Archives)
            {
                Ba2File[] entries = name == AudioLayout.VoicesArchive
                    ? [new Ba2File(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz", [0], false)]
                    : [];
                File.WriteAllBytes(Path.Combine(Locations.GameDataDirectory, name), Ba2Builder.Gnrl(entries));
            }

            try
            {
                string esm = new TinyPlugin().Write(_root.Path);
                new ESMLoader(Locations.DatabasePath) { Memory = MemoryBudget.Unlimited() }.LoadESM(esm, ct: TestContext.Current.CancellationToken);
                var water = new LodWaterHeights(new Dictionary<LodWaterCell, double>(),
                    new LodWaterReport(0, 0, 0, 0, 0, new Dictionary<string, int>()));
                var stages = new PipelineStages(Locations, MemoryBudget.Unlimited(), CancellationToken.None,
                    drainLateBakes: _ => 0, lodWater: water);
                stages.FinalizeDatabase(Task.CompletedTask);

                using var connection = new SqliteConnection(new SqliteConnectionStringBuilder
                { DataSource = Locations.DatabasePath, Pooling = false }.ToString());
                connection.Open();
                Assert.Equal(1, connection.ExecuteScalar<long>(
                    "SELECT COUNT(*) FROM voice_files WHERE info = @Info AND voice_type = @VoiceType AND response_number = 1",
                    new { Info = "0ABC12:Example0.esm", VoiceType = "Sample123Tone" }));
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(Locations.DatabasePath);
            }
        }

        private static readonly byte[] FontConfig =
            System.Text.Encoding.UTF8.GetBytes("fontlib \"Interface\\fonts_en.swf\"\nmap \"$Main\" = \"Main Family\" Normal\n");

        private static readonly byte[] FontLibrary = new SwfMovieBuilder().Font(1, "Main Family", layout: (19456, 5120, 1024)).Build();

        private static readonly byte[] SampleMenu = new SyntheticMenuSwfFixture().Build();

        private static readonly byte[] OtherMenu = new SwfMovieBuilder().Build();

        private static readonly Dictionary<string, ArtMovie> ArtMovies = SyntheticArtArchive.Movies();

        /// <summary>A game whose interface archive holds the installed language's translate table, font configuration and font library, the movies of the Pip-Boy art and two menus.</summary>
        private void CreateGame()
        {
            Directory.CreateDirectory(Path.Combine(Locations.Fo4Location, "Data"));
            File.WriteAllText(Path.Combine(Locations.Fo4Location, "Fallout4_Default.ini"), "[General]\nsLanguage=en\n");
            byte[] translate = [.. System.Text.Encoding.Unicode.GetPreamble(), .. System.Text.Encoding.Unicode.GetBytes("$Ok\tOK\r\n")];
            File.WriteAllBytes(Path.Combine(Locations.Fo4Location, "Data", "Fallout4 - Interface.ba2"), Ba2Builder.Gnrl(
            [
                new Ba2File(@"Interface\Translate_en.txt", translate, Compress: false),
                new Ba2File(@"Interface\FontConfig.txt", FontConfig, Compress: false),
                new Ba2File(@"Interface\fonts_en.swf", FontLibrary, Compress: false),
                new Ba2File(@"Interface\SampleMenu.swf", SampleMenu, Compress: false),
                new Ba2File(@"Interface\OtherMenu.swf", OtherMenu, Compress: false),
                .. ArtMovies.Values.Select(movie => new Ba2File(@"Interface\" + movie.Source, movie.Content, Compress: false)),
            ]));
        }

        private static StepSnapshot Step() => InstallProgress.Model!.GetSnapshot().Steps.Single(s => s.Name == InstallSteps.ExtractInterface);

        /// <summary>Every interface output as a current conversion of the game: each with the stamp its extractor records.</summary>
        private void CacheInterfaceAssets()
        {
            CreateGame();
            var config = SourceFingerprint.Of(@"Interface\FontConfig.txt", FontConfig);
            Directory.CreateDirectory(Locations.FontsOut);
            File.WriteAllBytes(Path.Combine(Locations.FontsOut, "cached.ttf"), [0]);
            string ffdec = FfdecVersionOrSkip();
            new ConversionStamp(FontExtractor.ExtractorVersion, "en", [config, SourceFingerprint.Of(@"Interface\fonts_en.swf", FontLibrary)], ffdec)
                .WriteSidecar(Locations.FontsOut);
            AssetConverter.UiLayout.UiLayoutExtractor.Extract(Locations.Fo4Location, Locations.SettingsDirectory, Locations.UiLayoutOut);
            Directory.CreateDirectory(Locations.PipboyArtOut);
            File.WriteAllText(InstallLayout.PipboyArtManifestFile(Locations.AssetsRoot), $"{{\"format\":{PipboyArtWriter.ManifestFormat},\"clips\":[]}}");
            var sources = ArtMovies.Values.OrderBy(movie => movie.Source, StringComparer.OrdinalIgnoreCase)
                .Select(movie => SourceFingerprint.Of(@"Interface\" + movie.Source, movie.Content));
            new ConversionStamp(PipboyArtExtractor.ExtractorVersion, null, [.. sources], ffdec).WriteSidecar(Locations.PipboyArtOut);
        }

        /// <summary>The ffdec version the converted outputs are stamped with; the test cannot run on a machine without the tool.</summary>
        private static string FfdecVersionOrSkip()
        {
            try
            {
                return Ffdec.Version(MemoryBudget.Unlimited(), TestContext.Current.CancellationToken);
            }
            catch (FfdecException e)
            {
                Assert.Skip($"ffdec is not usable here: {e.Message}");
                throw;
            }
        }

        [Theory]
        [InlineData(0, 0, null)]
        [InlineData(7, 7, null)]
        [InlineData(5, 6, "handled 5 NIFs but 6 were announced")]
        [InlineData(8, 6, "handled 8 NIFs but 6 were announced")]
        public void MeshCountMismatch_WarnsOnlyWhenTheHandledNumberDiffersFromTheAnnouncedOne(int processed, int announced, string? expectedFragment)
        {
            string? warning = PipelineStages.MeshCountMismatch(processed, announced);

            if (expectedFragment == null) Assert.Null(warning);
            else
            {
                Assert.StartsWith("WARNING:", warning, StringComparison.Ordinal);
                Assert.Contains(expectedFragment, warning, StringComparison.Ordinal);
            }
        }

        [Fact]
        public void ExtractInterfaceAssets_EveryInterfaceAssetAlreadyExtracted_ShowsTheStepAsSkipped()
        {
            CacheInterfaceAssets();

            new PipelineStages(Locations, MemoryBudget.Unlimited(), TestContext.Current.CancellationToken).ExtractInterfaceAssets();

            Assert.True(Step().WasSkipped);
            Assert.Equal(0, Step().Completed);
        }

        [Fact]
        public void CopyGameInis_CopiesTheCascadeWithoutTouchingAnyProgressStep()
        {
            InstallProgress.Stop();
            InstallProgress.Start([new StepDefinition(InstallSteps.CopyGameData, KnownTotal: InstallSteps.CopyGameDataTotal)]);
            Directory.CreateDirectory(Locations.Fo4Location);
            File.WriteAllText(Path.Combine(Locations.Fo4Location, "Fallout4_Default.ini"), "[General]");
            Directory.CreateDirectory(Locations.SettingsDirectory);
            File.WriteAllText(Path.Combine(Locations.SettingsDirectory, "Fallout4Prefs.ini"), "[Display]");

            new PipelineStages(Locations, MemoryBudget.Unlimited(), TestContext.Current.CancellationToken).CopyGameInis();

            Assert.Equal(["Fallout4_Default.ini", "Fallout4Prefs.ini"], Directory.GetFiles(Locations.DataOut).Select(Path.GetFileName).Order());
            var step = InstallProgress.Model!.GetSnapshot().Steps.Single(step => step.Name == InstallSteps.CopyGameData);
            Assert.Equal((StepStatus.Pending, 0L), (step.Status, step.Completed));
        }

        private PipelineStages Stages() => new(Locations, MemoryBudget.Unlimited(), TestContext.Current.CancellationToken);

        private static PendingExtraction Pending(string detail, Action run) => new(detail, run);

        [Fact]
        public void ExtractInterfaceAssets_SomeExtractorsHaveWork_TotalsOnlyThemAndTicksEachWhenItIsDone()
        {
            var seenWhileRunning = new List<(string Detail, bool Preparing, long Total, long Completed)>();
            PendingExtraction Extraction(string detail) => Pending(detail, () =>
            {
                var step = Step();
                seenWhileRunning.Add((step.Detail!, step.IsPreparing, step.Total, step.Completed));
            });

            Stages().ExtractInterfaceAssets([() => Extraction("fonts"), () => null, () => Extraction("art")]);

            Assert.Equal([("fonts", false, 2L, 0L), ("art", false, 2L, 1L)], seenWhileRunning);
            Assert.Equal((StepStatus.Done, 2L, 2L), (Step().Status, Step().Total, Step().Completed));
            Assert.False(Step().WasSkipped);
        }

        [Fact]
        public void ExtractInterfaceAssets_EveryExtractorIsCurrent_ShowsTheStepAsSkippedWithoutATotal()
        {
            Stages().ExtractInterfaceAssets([() => null, () => null, () => null]);

            Assert.True(Step().WasSkipped);
            Assert.Equal(0, Step().Total);
            Assert.Equal(0, Step().Completed);
        }

        [Fact]
        public void ExtractInterfaceAssets_AllExtractorsArePlannedBeforeAnyRunsAndThePlanningReadsAsPreparing()
        {
            var order = new List<string>();
            var preparingWhilePlanning = new List<bool>();
            Func<PendingExtraction?> Planner(string name) => () =>
            {
                order.Add($"plan {name}");
                preparingWhilePlanning.Add(Step().IsPreparing);
                return Pending(name, () => order.Add($"run {name}"));
            };

            Stages().ExtractInterfaceAssets([Planner("fonts"), Planner("layout"), Planner("art")]);

            Assert.Equal(["plan fonts", "plan layout", "plan art", "run fonts", "run layout", "run art"], order);
            Assert.All(preparingWhilePlanning, Assert.True);
        }

        [Fact]
        public void ExtractInterfaceAssets_Cancelled_ThrowsBeforeExtractingAnything()
        {
            using var cts = new CancellationTokenSource();
            cts.Cancel();

            Assert.ThrowsAny<OperationCanceledException>(() => new PipelineStages(Locations, MemoryBudget.Unlimited(), cts.Token).ExtractInterfaceAssets());

            Assert.False(Directory.Exists(Locations.FontsOut));
        }
    }
}
