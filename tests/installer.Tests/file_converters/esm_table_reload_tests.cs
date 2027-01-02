using AssetConverter;
using AssetConverter.Audio;
using AssetConverter.Pipeline;
using Dapper;
using InstallerTests.Archives;
using InstallerTests.Support;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    [CollectionDefinition(Name, DisableParallelization = true)]
    public sealed class InstallerExitCodeGroup
    {
        public const string Name = "Installer exit code";
    }

    [Collection(InstallerExitCodeGroup.Name)]
    public sealed class InstallerTableReloadDecisionTests : IDisposable
    {
        readonly TempDirectory _root = new();
        readonly StringWriter _output = new();
        readonly StringWriter _error = new();
        readonly List<string> _calls = [];
        readonly int _previousExitCode = Environment.ExitCode;

        public InstallerTableReloadDecisionTests() => Environment.ExitCode = 0;

        public void Dispose()
        {
            Environment.ExitCode = _previousExitCode;
            _output.Dispose();
            _error.Dispose();
            _root.Dispose();
        }

        EsmOnlyServices Services(bool failReload = false) => new(
            () => _calls.Add("stage"),
            () => { _calls.Add("resolve"); return "synthetic-source"; },
            (table, _) => { _calls.Add("prepare:" + table); return () => { _calls.Add("write"); return true; }; },
            (_, _, report) =>
            {
                _calls.Add("reload");
                if (!failReload) return EsmReloadOutcome.Complete;
                report("synthetic reload failure");
                return EsmReloadOutcome.Failed;
            });

        int Run(string selection, EsmOnlyServices services, Lazy<MemoryBudget>? memory = null) =>
            InstallerTableReload.RunEsmOnly(
                ["esm-only", "--tables", selection],
                new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install")),
                Path.Combine(_root.Path, "settings"), memory ?? new Lazy<MemoryBudget>(MemoryBudget.Unlimited),
                _output, _error, (_, _) => "unused-source", (_, _) => { }, (_, _, step) => { step(); return true; }, services);

        InstallLocations CreateVoiceArchiveGame()
        {
            var locations = new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));
            Directory.CreateDirectory(locations.GameDataDirectory);
            Directory.CreateDirectory(locations.DataOut);
            File.WriteAllBytes(locations.DatabasePath, []);
            foreach (string name in AudioLayout.Archives)
            {
                Ba2File[] entries = name == AudioLayout.VoicesArchive
                    ? [new Ba2File(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz", [0], false)]
                    : [];
                File.WriteAllBytes(Path.Combine(locations.GameDataDirectory, name), Ba2Builder.Gnrl(entries));
            }
            return locations;
        }

        static long CountVoiceRows(string database)
        {
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder
            { DataSource = database, Pooling = false }.ToString());
            connection.Open();
            Assert.Equal(1, connection.ExecuteScalar<long>(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'voice_files'"));
            return connection.ExecuteScalar<long>("SELECT COUNT(*) FROM voice_files");
        }

        [Fact]
        public void AddnOnlyDefaultReportsMissingEsm()
        {
            var locations = new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));
            string missing = Path.Combine(_root.Path, "missing.esm");
            int result = InstallerTableReload.RunAddnOnly(locations, _root.Path,
                new Lazy<MemoryBudget>(MemoryBudget.Unlimited), _error, (_, _) => missing,
                (_, _) => throw new InvalidOperationException("Unexpected preload"),
                (_, _, _) => throw new InvalidOperationException("Unexpected post-step"));

            Assert.Equal(1, result);
            Assert.Equal($"Fallout4.esm not found at {missing}." + Environment.NewLine, _error.ToString());
        }

        [Fact]
        public void ArchiveOnlyDefaultReportsReadFailure()
        {
            var locations = new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));
            Directory.CreateDirectory(locations.DataOut);
            File.WriteAllBytes(locations.DatabasePath, []);
            int result = InstallerTableReload.RunEsmOnly(
                ["esm-only", "--tables", "voice_files"], locations, _root.Path,
                new Lazy<MemoryBudget>(MemoryBudget.Unlimited), _output, _error,
                (_, _) => throw new InvalidOperationException("Unexpected source resolution"),
                (_, _) => throw new InvalidOperationException("Unexpected preload"),
                (_, _, _) => throw new InvalidOperationException("Unexpected post-step"));

            Assert.Equal(1, result);
            Assert.Contains("Table voice_files could not be read from the game's archives:", _error.ToString());
        }

        [Fact]
        public void ConversionCommandReportsConversionErrors()
        {
            InstallerTableReload.RunConversionCommand(() => throw new FfmpegException("synthetic conversion failure"), () => _error);

            Assert.Equal(InstallSession.ExitFailed, Environment.ExitCode);
            Assert.Equal("ERROR: synthetic conversion failure" + Environment.NewLine, _error.ToString());
        }

        [Fact]
        public void ConversionCommandPropagatesOtherErrors()
        {
            var failure = new IOException("synthetic IO failure");
            var thrown = Assert.Throws<IOException>(() =>
                InstallerTableReload.RunConversionCommand(() => throw failure, () => _error));

            Assert.Same(failure, thrown);
            Assert.Equal(0, Environment.ExitCode);
            Assert.Equal("", _error.ToString());
        }

        [Fact]
        public void VoiceFilesOnlyDefaultWritesVoiceRows()
        {
            var locations = CreateVoiceArchiveGame();
            try
            {
                Assert.Equal(0, InstallerTableReload.RunVoiceFilesOnly(locations));
                Assert.Equal(1, CountVoiceRows(locations.DatabasePath));
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(locations.DatabasePath);
            }
        }

        [Fact]
        public void ArchiveOnlyDefaultWritesVoiceRowsWithoutMemory()
        {
            var locations = CreateVoiceArchiveGame();
            var memory = new Lazy<MemoryBudget>(() => throw new InvalidOperationException("Unexpected memory access"));
            try
            {
                int result = InstallerTableReload.RunEsmOnly(
                    ["esm-only", "--tables", "voice_files"], locations, _root.Path, memory, _output, _error,
                    (_, _) => throw new InvalidOperationException("Unexpected source resolution"),
                    (_, _) => throw new InvalidOperationException("Unexpected preload"),
                    (_, _, _) => throw new InvalidOperationException("Unexpected post-step"));
                Assert.Equal(0, result);
                Assert.Empty(_error.ToString());
                Assert.Equal(1, CountVoiceRows(locations.DatabasePath));
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(locations.DatabasePath);
            }
        }

        [Fact]
        public void UsageErrorReportsFailureWithoutEvaluatingMemory()
        {
            int evaluations = 0;
            var memory = new Lazy<MemoryBudget>(() => { evaluations++; return MemoryBudget.Unlimited(); });
            int result = InstallerTableReload.RunEsmOnly(
                ["esm-only", "--unknown"],
                new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install")),
                Path.Combine(_root.Path, "settings"), memory, _output, _error, (_, _) => "unused",
                (_, _) => { }, (_, _, step) => { step(); return true; }, Services());

            Assert.Equal(1, result);
            Assert.Equal("Usage: esm-only [--tables <table>[,<table>...]]" + Environment.NewLine, _error.ToString());
            Assert.Equal(0, evaluations);
            Assert.Empty(_calls);
        }

        [Fact]
        public void AddnOnlyForwardsPlanAndExitCode()
        {
            Environment.ExitCode = 23;
            var calls = new List<(TableReloadPlan Plan, string Source)>();
            var services = new AddnOnlyServices(() => "synthetic-source", (plan, source, _) =>
            {
                calls.Add((plan, source));
                return EsmReloadOutcome.Complete;
            });
            var locations = new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));

            int result = InstallerTableReload.RunAddnOnly(locations, Path.Combine(_root.Path, "settings"),
                new Lazy<MemoryBudget>(MemoryBudget.Unlimited), _error, (_, _) => "unused-source",
                (_, _) => { }, (_, _, step) => { step(); return true; }, services);

            var call = Assert.Single(calls);
            Assert.Equal(["addon_nodes"], call.Plan.Requested);
            Assert.Equal("synthetic-source", call.Source);
            Assert.Equal(23, result);
        }

        [Fact]
        public void VoiceFilesOnlyForwardsPathsAndExitCode()
        {
            Environment.ExitCode = 23;
            var calls = new List<(string Database, string GameData)>();
            var locations = new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));

            int result = InstallerTableReload.RunVoiceFilesOnly(locations, (database, gameData) =>
            {
                calls.Add((database, gameData));
                return 42;
            });

            var call = Assert.Single(calls);
            Assert.Equal(locations.DatabasePath, call.Database);
            Assert.Equal(locations.GameDataDirectory, call.GameData);
            Assert.Equal(23, result);
        }

        [Fact]
        public void SelectionErrorReturnsFailureWithoutStaging()
        {
            var expected = Assert.Throws<TableSelectionException>(() => TableSelection.Create(["invented_table"]));
            int result = Run("invented_table", Services());

            Assert.Equal(1, result);
            Assert.Equal(expected.Message + Environment.NewLine, _error.ToString());
            Assert.Empty(_calls);
        }

        [Fact]
        public void ArchiveOnlyDoesNotStageResolveOrReloadEsm()
        {
            int result = Run("voice_files", Services());

            Assert.Equal(["prepare:voice_files", "write"], _calls);
            Assert.Equal(0, result);
        }

        [Fact]
        public void FailedReloadReturnsFailureAndReportsText()
        {
            int result = Run("addon_nodes", Services(failReload: true));

            Assert.Equal(1, result);
            Assert.Equal("synthetic reload failure" + Environment.NewLine, _error.ToString());
        }

        [Fact]
        public void MixedSelectionRunsStepsInOrder()
        {
            int result = Run("addon_nodes,voice_files", Services());

            Assert.Equal(["prepare:voice_files", "stage", "resolve", "reload", "write"], _calls);
            Assert.Equal(0, result);
        }

        [Fact]
        public void SelectionErrorDoesNotEvaluateMemory()
        {
            int evaluations = 0;
            var memory = new Lazy<MemoryBudget>(() => { evaluations++; return MemoryBudget.Unlimited(); });
            int result = Run("invented_table", Services(), memory);

            Assert.Equal(0, evaluations);
            Assert.Equal(1, result);
        }
    }

    [CollectionDefinition(Name, DisableParallelization = true)]
    public sealed class ReloadSettingsGroup : ICollectionFixture<LoadedFixtureDatabase>
    {
        public const string Name = "Reload settings environment";
    }

    [Collection(ReloadSettingsGroup.Name)]
    public sealed class InstallerTableReloadTests(LoadedFixtureDatabase fixture)
    {
        [Fact]
        public void EsmOnlyDefaultReportsMissingDatabase()
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            var locations = new InstallLocations(strings.Game, Path.Combine(root.Path, "install"));
            string settings = Path.Combine(root.Path, "settings");
            Directory.CreateDirectory(locations.StagedMaterials);
            Directory.CreateDirectory(settings);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            File.WriteAllText(Path.Combine(settings, "Fallout4.ini"), "[General]\nsLanguage=en\n");
            File.WriteAllBytes(Path.Combine(locations.GameDataDirectory, "Fallout4 - Materials.ba2"), Ba2Builder.Gnrl([]));
            int previousExitCode = Environment.ExitCode;
            using var output = new StringWriter();
            using var error = new StringWriter();
            try
            {
                Environment.ExitCode = 0;
                int result = InstallerTableReload.RunEsmOnly(["esm-only", "--tables", "addon_nodes"], locations,
                    settings, new Lazy<MemoryBudget>(MemoryBudget.Unlimited), output, error, (_, _) => fixture.EsmPath,
                    (_, _) => throw new InvalidOperationException("Unexpected preload"),
                    (_, _, _) => throw new InvalidOperationException("Unexpected post-step"));

                Assert.Equal(1, result);
                Assert.Equal($"No database at {locations.DatabasePath}; run esm-only without --tables first." +
                    Environment.NewLine, error.ToString());
            }
            finally
            {
                Environment.ExitCode = previousExitCode;
            }
        }

        [Fact]
        public void EsmOnlyDefaultsStageAndReloadDatabase()
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            string decoySettings = Path.Combine(root.Path, "decoy-settings");
            var locations = new InstallLocations(strings.Game, Path.Combine(root.Path, "install"), decoySettings);
            string settings = Path.Combine(root.Path, "settings");
            Directory.CreateDirectory(locations.DataOut);
            Directory.CreateDirectory(locations.StagedMaterials);
            Directory.CreateDirectory(settings);
            Directory.CreateDirectory(decoySettings);
            fixture.CopyDatabaseTo(locations.DatabasePath);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            File.WriteAllText(Path.Combine(settings, "Fallout4.ini"), "[General]\nsLanguage=en\n");
            File.WriteAllText(Path.Combine(decoySettings, "Fallout4.ini"), "[General]\nsLanguage=fr\n");
            File.WriteAllBytes(Path.Combine(locations.GameDataDirectory, "Fallout4 - Materials.ba2"),
                Ba2Builder.Gnrl([new Ba2File(@"Materials\Props\Invented.bgsm", [1, 2, 3], false)]));
            int previousExitCode = Environment.ExitCode;
            using var output = new StringWriter();
            using var error = new StringWriter();
            int memoryEvaluations = 0;
            var memory = new Lazy<MemoryBudget>(() => { memoryEvaluations++; return MemoryBudget.Unlimited(); });
            try
            {
                using (var connection = new SqliteConnection(new SqliteConnectionStringBuilder
                { DataSource = locations.DatabasePath, Pooling = false }.ToString()))
                {
                    connection.Open();
                    connection.Execute("INSERT INTO addon_nodes (form_key) VALUES (@Key)", new { Key = "FA1234:Invented.esm" });
                }
                Environment.ExitCode = 0;
                int result = -1;
                var exception = Record.Exception(() =>
                {
                    result = InstallerTableReload.RunEsmOnly(["esm-only", "--tables", "addon_nodes"], locations,
                        settings, memory, output, error, (staging, game) =>
                        {
                            Assert.Equal(locations.StagingRoot, staging);
                            Assert.Equal(locations.Fo4Location, game);
                            return fixture.EsmPath;
                        },
                        (_, _) => throw new InvalidOperationException("Unexpected preload"),
                        (_, _, step) => { step(); return true; });
                });

                Assert.Null(exception);
                Assert.Equal(0, result);
                Assert.Equal(1, memoryEvaluations);
                Assert.Equal("", error.ToString());
                Assert.True(File.Exists(Path.Combine(locations.StagedMaterials, "Props", "Invented.bgsm")));
                using var check = new SqliteConnection(new SqliteConnectionStringBuilder
                { DataSource = locations.DatabasePath, Pooling = false }.ToString());
                check.Open();
                Assert.Equal(0, check.ExecuteScalar<long>(
                    "SELECT COUNT(*) FROM addon_nodes WHERE form_key = @Key", new { Key = "FA1234:Invented.esm" }));
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(locations.DatabasePath);
                Environment.ExitCode = previousExitCode;
            }
        }

        [Fact]
        public void MaterialSwapDefaultPreloadReceivesStagingAndTextures()
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            var locations = new InstallLocations(strings.Game, Path.Combine(root.Path, "install"));
            Directory.CreateDirectory(locations.StagedMaterials);
            Directory.CreateDirectory(locations.GameDataDirectory);
            File.WriteAllBytes(Path.Combine(locations.GameDataDirectory, "Fallout4 - Materials.ba2"), Ba2Builder.Gnrl([]));
            string? previousTextures = PaletteBaker.SourceTexturesOverride;
            int previousExitCode = Environment.ExitCode;
            using var output = new StringWriter();
            using var error = new StringWriter();
            var stop = new InvalidOperationException("Stop after preload");
            try
            {
                var thrown = Assert.Throws<InvalidOperationException>(() => InstallerTableReload.RunEsmOnly(
                    ["esm-only", "--tables", "material_swaps"], locations, root.Path,
                    new Lazy<MemoryBudget>(MemoryBudget.Unlimited), output, error, (_, _) => fixture.EsmPath,
                    (staging, textures) =>
                    {
                        Assert.Equal(locations.StagingRoot, staging);
                        Assert.Equal(locations.TexturesOut, textures);
                        throw stop;
                    }, (_, _, _) => throw new InvalidOperationException("Unexpected post-step")));
                Assert.Same(stop, thrown);
            }
            finally
            {
                PaletteBaker.SourceTexturesOverride = previousTextures;
                Environment.ExitCode = previousExitCode;
            }
        }

        [Fact]
        public void StaticReloadBackfillsFromDefaultMeshesDirectory()
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            var locations = new InstallLocations(strings.Game, Path.Combine(root.Path, "install"));
            string settings = Path.Combine(root.Path, "settings");
            string lod = Path.Combine(locations.MeshesOut, "LOD", "Invented");
            Directory.CreateDirectory(locations.DataOut);
            Directory.CreateDirectory(locations.StagedMaterials);
            Directory.CreateDirectory(settings);
            Directory.CreateDirectory(lod);
            File.WriteAllBytes(Path.Combine(lod, "Object_LOD.glb"), []);
            fixture.CopyDatabaseTo(locations.DatabasePath);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            File.WriteAllText(Path.Combine(settings, "Fallout4.ini"), "[General]\nsLanguage=en\n");
            File.WriteAllBytes(Path.Combine(locations.GameDataDirectory, "Fallout4 - Materials.ba2"), Ba2Builder.Gnrl([]));
            var plugin = new TinyPlugin();
            plugin.AddStatic("InventedObject", @"Invented\Object.nif");
            string esm = plugin.Write(root.Path);
            int previousExitCode = Environment.ExitCode;
            using var output = new StringWriter();
            using var error = new StringWriter();
            try
            {
                Environment.ExitCode = 0;
                int result = InstallerTableReload.RunEsmOnly(
                    ["esm-only", "--tables", "statics"], locations, settings,
                    new Lazy<MemoryBudget>(MemoryBudget.Unlimited), output, error, (_, _) => esm,
                    (_, _) => throw new InvalidOperationException("Unexpected preload"),
                    (_, _, step) => { step(); return true; });
                Assert.Equal(0, result);
                Assert.Equal("", error.ToString());
                using var connection = new SqliteConnection(new SqliteConnectionStringBuilder
                { DataSource = locations.DatabasePath, Pooling = false }.ToString());
                connection.Open();
                Assert.Equal(@"lod\invented\object_lod.nif", connection.ExecuteScalar<string>(
                    "SELECT lod_model_path FROM statics WHERE form_key = @Key", new { Key = plugin["InventedObject"] }));
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(locations.DatabasePath);
                Environment.ExitCode = previousExitCode;
            }
        }

        [Fact]
        public void AddnOnlyDefaultReloadsDatabase()
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            var locations = new InstallLocations(strings.Game, Path.Combine(root.Path, "install"));
            string settings = Path.Combine(root.Path, "settings");
            Directory.CreateDirectory(locations.DataOut);
            Directory.CreateDirectory(settings);
            fixture.CopyDatabaseTo(locations.DatabasePath);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            File.WriteAllText(Path.Combine(settings, "Fallout4.ini"), "[General]\nsLanguage=en\n");
            int previousExitCode = Environment.ExitCode;
            using var error = new StringWriter();
            int memoryReads = 0;
            var memory = new Lazy<MemoryBudget>(() => MemoryBudget.FromLimit(64L * 1024 * 1024 * 1024,
                usedBytes: () => { Interlocked.Increment(ref memoryReads); return 0; }));
            try
            {
                using (var connection = new SqliteConnection(new SqliteConnectionStringBuilder
                { DataSource = locations.DatabasePath, Pooling = false }.ToString()))
                {
                    connection.Open();
                    connection.Execute("INSERT INTO addon_nodes (form_key) VALUES (@Key)", new { Key = "FA1234:Invented.esm" });
                }
                Environment.ExitCode = 0;
                int result = InstallerTableReload.RunAddnOnly(locations, settings,
                    memory, error, (staging, game) =>
                    {
                        Assert.Equal(locations.StagingRoot, staging);
                        Assert.Equal(locations.Fo4Location, game);
                        return fixture.EsmPath;
                    },
                    (_, _) => throw new InvalidOperationException("Unexpected preload"),
                    (_, _, step) => { step(); return true; });

                Assert.Equal(0, result);
                Assert.True(memoryReads > 0);
                Assert.Equal("", error.ToString());
                using var check = new SqliteConnection(new SqliteConnectionStringBuilder
                { DataSource = locations.DatabasePath, Pooling = false }.ToString());
                check.Open();
                Assert.Equal(0, check.ExecuteScalar<long>(
                    "SELECT COUNT(*) FROM addon_nodes WHERE form_key = @Key", new { Key = "FA1234:Invented.esm" }));
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(locations.DatabasePath);
                Environment.ExitCode = previousExitCode;
            }
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void ReloadReportsDatabaseFailures(bool corrupt)
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            string database = Path.Combine(root.Path, "data.db");
            if (corrupt) File.WriteAllBytes(database, [1, 2, 3, 4]);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            var errors = new List<string>();
            try
            {
                var result = InstallerTableReload.ReloadEsmTables(
                    TableReloadPlan.Create(["addon_nodes"]), database, fixture.EsmPath, strings.Game,
                    root.Path, strings.Staging, root.Path, root.Path, MemoryBudget.Unlimited(),
                    errors.Add, (_, _) => { }, (_, _, _) => throw new InvalidOperationException("Unexpected post-step"),
                    (_, _) => "en");

                Assert.Equal(EsmReloadOutcome.Failed, result);
                string error = Assert.Single(errors);
                if (corrupt)
                    Assert.StartsWith("Database error, the transaction was rolled back and the previous data is intact:", error);
                else
                    Assert.Equal($"No database at {database}; run esm-only without --tables first.", error);
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(database);
            }
        }

        [Theory]
        [InlineData("material_swaps", "MODC synthesis")]
        [InlineData("doors", "door trigger bounds")]
        [InlineData("statics", "LOD backfill")]
        [InlineData("addon_nodes", "path normalization")]
        public void FailedPostStepReportsCommittedOutcome(string table, string failedStep)
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            string database = Path.Combine(root.Path, "data.db");
            fixture.CopyDatabaseTo(database);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            Directory.CreateDirectory(Path.Combine(strings.Staging, "textures"));
            var errors = new List<string>();
            var steps = new List<string>();
            try
            {
                var result = InstallerTableReload.ReloadEsmTables(
                    TableReloadPlan.Create([table]), database, fixture.EsmPath, strings.Game,
                    root.Path, strings.Staging, root.Path, root.Path, MemoryBudget.Unlimited(),
                    errors.Add, (_, _) => { }, (name, _, _) => { steps.Add(name); return name != failedStep; },
                    (_, _) => "en");

                Assert.Equal(EsmReloadOutcome.CommittedWithFailedPostStep, result);
                Assert.Equal(failedStep, steps[^1]);
                Assert.Empty(errors);
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(database);
            }
        }

        [Fact]
        public void MissingEsmReportsFailure()
        {
            using var root = new TempDirectory();
            string esm = Path.Combine(root.Path, "missing.esm");
            var errors = new List<string>();

            var result = InstallerTableReload.ReloadEsmTables(
                TableReloadPlan.Create(["addon_nodes"]), Path.Combine(root.Path, "data.db"), esm,
                root.Path, root.Path, root.Path, root.Path, root.Path, MemoryBudget.Unlimited(),
                errors.Add, (_, _) => throw new InvalidOperationException("Unexpected preload"),
                (_, _, _) => throw new InvalidOperationException("Unexpected post-step"));

            Assert.Equal(EsmReloadOutcome.Failed, result);
            Assert.Equal($"Fallout4.esm not found at {esm}.", Assert.Single(errors));
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void FullRebuildHandlesVoiceRowsAndConversionErrors(bool duplicateVoice)
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            var locations = new InstallLocations(strings.Game, Path.Combine(root.Path, "install"));
            string settings = Path.Combine(root.Path, "settings");
            string? previousTextures = PaletteBaker.SourceTexturesOverride;
            int previousExitCode = Environment.ExitCode;
            try
            {
                Environment.ExitCode = 0;
                Directory.CreateDirectory(settings);
                Directory.CreateDirectory(locations.DataOut);
                Directory.CreateDirectory(Path.Combine(locations.StagingRoot, "textures"));
                File.WriteAllText(locations.DatabasePath, "old database");
                File.WriteAllText(locations.DatabasePath + "-wal", "old wal");
                File.WriteAllText(locations.DatabasePath + "-shm", "old shm");
                strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
                File.WriteAllText(Path.Combine(settings, "Fallout4.ini"), "[General]\nsLanguage=en\n");
                foreach (string name in new[] { "Fallout4 - Meshes.ba2", "Fallout4 - MeshesExtra.ba2" })
                    File.WriteAllBytes(Path.Combine(locations.GameDataDirectory, name), Ba2Builder.Gnrl([]));
                foreach (string name in AudioLayout.Archives)
                {
                    Ba2File[] files = name == AudioLayout.VoicesArchive
                        ? duplicateVoice
                            ? [new Ba2File(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz", [0], Compress: false),
                               new Ba2File(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_01.fuz", [0], Compress: false)]
                            : [new Ba2File(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz", [0], Compress: false)]
                        : [];
                    File.WriteAllBytes(Path.Combine(locations.GameDataDirectory, name), Ba2Builder.Gnrl(files));
                }

                string esmPath = new TinyPlugin().Write(root.Path);
                var services = new EsmOnlyServices(() => { }, () => esmPath,
                    (_, _) => throw new InvalidOperationException("Unexpected archive selection"),
                    (_, _, _) => throw new InvalidOperationException("Unexpected selected reload"));
                using var output = new StringWriter();
                using var error = new StringWriter();
                int result = -1;
                var exception = Record.Exception(() =>
                {
                    result = InstallerTableReload.RunEsmOnly(["esm-only"], locations, settings,
                        new Lazy<MemoryBudget>(MemoryBudget.Unlimited), output, error,
                        (_, _) => throw new InvalidOperationException("Unexpected source resolution"),
                        (_, _) =>
                        {
                            Assert.False(File.Exists(locations.DatabasePath));
                            Assert.False(File.Exists(locations.DatabasePath + "-wal"));
                            Assert.False(File.Exists(locations.DatabasePath + "-shm"));
                        }, (_, _, step) => { step(); return true; }, services);
                });

                Assert.Null(exception);
                if (duplicateVoice)
                {
                    Assert.Equal(InstallSession.ExitFailed, result);
                    Assert.Equal(InstallSession.ExitFailed, Environment.ExitCode);
                    string prefix = "ERROR: 1 dialogue response(s) have more than one voice file: " +
                        "response 1 of 0ABC12:Example0.esm for voice type Sample123Tone: ";
                    string first = "'sound/voice/example0.esm/sample123tone/000abc12_1.flac'";
                    string second = "'sound/voice/example0.esm/sample123tone/000abc12_01.flac'";
                    Assert.Contains(error.ToString(), new[]
                    {
                        prefix + first + " and " + second + Environment.NewLine,
                        prefix + second + " and " + first + Environment.NewLine
                    });
                    return;
                }

                Assert.Equal(0, result);
                Assert.Equal("", error.ToString());
                using var connection = new SqliteConnection(new SqliteConnectionStringBuilder
                { DataSource = locations.DatabasePath, Pooling = false }.ToString());
                connection.Open();
                Assert.Equal(1, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM voice_files"));
                Assert.Equal(1, connection.ExecuteScalar<long>(
                    "SELECT COUNT(*) FROM voice_files WHERE info = @Info AND voice_type = @VoiceType " +
                    "AND response_number = @Response AND file_key = @FileKey",
                    new
                    {
                        Info = "0ABC12:Example0.esm",
                        VoiceType = "Sample123Tone",
                        Response = 1,
                        FileKey = "sound/voice/example0.esm/sample123tone/000abc12_1.flac"
                    }));
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(locations.DatabasePath);
                PaletteBaker.SourceTexturesOverride = previousTextures;
                Environment.ExitCode = previousExitCode;
            }
        }

        [Fact]
        public void SettingsOverrideIsUsedForReload()
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            string database = Path.Combine(root.Path, "data.db");
            string settingsOverride = Path.Combine(root.Path, "custom-settings");
            string? observedSettings = null;
            string? previousSettings = Environment.GetEnvironmentVariable(LaunchArguments.SettingsDirectoryVariable);
            fixture.CopyDatabaseTo(database);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            var errors = new List<string>();
            try
            {
                Environment.SetEnvironmentVariable(LaunchArguments.SettingsDirectoryVariable, settingsOverride);
                string settingsDirectory = Environment.GetEnvironmentVariable(LaunchArguments.SettingsDirectoryVariable)
                    ?? GameIniFiles.DocumentsDirectory();
                var result = InstallerTableReload.ReloadEsmTables(
                    TableReloadPlan.Create(["addon_nodes"]), database, fixture.EsmPath, strings.Game,
                    settingsDirectory, strings.Staging, root.Path, root.Path, MemoryBudget.Unlimited(),
                    errors.Add, (_, _) => { }, (_, _, step) => { step(); return true; },
                    (_, settings) => { observedSettings = settings; return "en"; });

                Assert.Equal(settingsOverride, observedSettings);
                Assert.Equal(EsmReloadOutcome.Complete, result);
                Assert.Empty(errors);
            }
            finally
            {
                Environment.SetEnvironmentVariable(LaunchArguments.SettingsDirectoryVariable, previousSettings);
                EsmDatabaseConnections.ReleasePooled(database);
            }
        }

        [Fact]
        public void ReloadReportsMissingTable()
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            string database = Path.Combine(root.Path, "data.db");
            fixture.CopyDatabaseTo(database);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            var errors = new List<string>();
            var plan = TableReloadPlan.ForJobs([
                new RecordJob(["invented_missing_table"], [], (_, _, _, _) => Task.CompletedTask)
            ]);
            try
            {
                var result = InstallerTableReload.ReloadEsmTables(
                    plan, database, fixture.EsmPath, strings.Game, root.Path, strings.Staging,
                    root.Path, root.Path, MemoryBudget.Unlimited(), errors.Add,
                    (_, _) => throw new InvalidOperationException("Unexpected preload"),
                    (_, _, _) => throw new InvalidOperationException("Unexpected post-step"), (_, _) => "en");

                Assert.Equal(EsmReloadOutcome.Failed, result);
                Assert.Equal($"Database {database} lacks table(s) invented_missing_table even after applying the schema.",
                    Assert.Single(errors));
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(database);
            }
        }

        [Fact]
        public void ReloadWithoutSpecialPostStepsReturnsComplete()
        {
            using var root = new TempDirectory();
            using var strings = new StringTablesTests();
            string database = Path.Combine(root.Path, "data.db");
            fixture.CopyDatabaseTo(database);
            strings.WriteArchive([0, 0, 0, 0, 0, 0, 0, 0]);
            var errors = new List<string>();
            try
            {
                var result = InstallerTableReload.ReloadEsmTables(
                    TableReloadPlan.Create(["addon_nodes"]), database, fixture.EsmPath, strings.Game,
                    root.Path, strings.Staging, root.Path, root.Path, MemoryBudget.Unlimited(),
                    errors.Add, (_, _) => { }, (_, _, step) => { step(); return true; }, (_, _) => "en");

                Assert.Equal(EsmReloadOutcome.Complete, result);
                Assert.Empty(errors);
            }
            finally
            {
                EsmDatabaseConnections.ReleasePooled(database);
            }
        }
    }

    // ESMLoader.ReloadTablesAsync against a copy of the freshly loaded fixture database: only the planned tables
    // (and their records rows) are rebuilt, inside one transaction.
    [Collection(FixtureEsm.Name)]
    public sealed class EsmTableReloadTests : IDisposable
    {
        readonly LoadedFixtureDatabase _fixture;
        readonly TempDirectory _directory = new();
        readonly string _dbPath;

        public EsmTableReloadTests(LoadedFixtureDatabase fixture)
        {
            _fixture = fixture;
            _dbPath = Path.Combine(_directory.Path, "data.db");
            fixture.CopyDatabaseTo(_dbPath);
        }

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(_dbPath);
            _directory.Dispose();
        }

        Task Reload(params string[] tables) =>
            new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(_fixture.EsmPath, TableReloadPlan.Create(tables), TestContext.Current.CancellationToken);

        SqliteConnection Open()
        {
            var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = _dbPath, Pooling = false }.ToString());
            connection.Open();
            return connection;
        }

        T Scalar<T>(string sql, object? parameters = null)
        {
            using var connection = Open();
            return connection.QuerySingle<T>(sql, parameters);
        }

        void Execute(string sql)
        {
            using var connection = Open();
            connection.Execute(sql);
        }

        List<string> Dump(string sql)
        {
            using var connection = Open();
            return connection.Query(sql).Select(row => string.Join("|", ((IDictionary<string, object?>)row).Values)).ToList();
        }

        [Fact]
        public async Task Reload_Statics_RemovesStaleRowsAndRestoresEditedOnes()
        {
            Execute("INSERT INTO records (form_key, record_type, editor_id, source_plugin) VALUES ('0FFFFF:Fixture.esm', 'STAT', 'Stale', 'Fixture.esm')");
            Execute("INSERT INTO statics (form_key, editor_id, model_path) VALUES ('0FFFFF:Fixture.esm', 'Stale', 'stale.nif')");
            Execute($"UPDATE statics SET model_path = 'tampered.nif' WHERE form_key = '{_fixture.KeyOf("WallStatic")}'");

            await Reload("statics");

            Assert.Equal(0, Scalar<long>("SELECT COUNT(*) FROM statics WHERE form_key = '0FFFFF:Fixture.esm'"));
            Assert.Equal(0, Scalar<long>("SELECT COUNT(*) FROM records WHERE form_key = '0FFFFF:Fixture.esm'"));
            Assert.Equal(LoadedFixtureDatabase.ModelOfWall,
                Scalar<string>("SELECT model_path FROM statics WHERE form_key = @key", new { key = _fixture.KeyOf("WallStatic") }));
        }

        [Fact]
        public async Task Reload_PrintsTheReadFailuresItTolerated_AndClearsTheTally()
        {
            var loader = new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() };
            loader.ReadFailures.Record("TEST site", new InvalidCastException("not a number"), "0ABCDE:Fixture.esm");
            var printed = new StringWriter();

            using (FlowConsole.RedirectOut(printed))
                await loader.ReloadTablesAsync(_fixture.EsmPath, TableReloadPlan.Create(["statics"]), TestContext.Current.CancellationToken);

            Assert.Contains("WARNING: 1 unreadable reads at TEST site (first: 0ABCDE:Fixture.esm - InvalidCastException: not a number)", printed.ToString(), StringComparison.Ordinal);
            Assert.Equal(0, loader.ReadFailures.Total);
        }

        [Fact]
        public async Task Reload_ObjectModifications_ResolvesAttachPointNamesFromTheKeywordsAlreadyInTheDatabase()
        {
            Execute("UPDATE object_modifications SET attach_point_name = NULL, attach_parent_slots = NULL");

            await Reload("object_modifications");

            Assert.Equal(LoadedFixtureDatabase.GripAttachPoint,
                Scalar<string>("SELECT attach_point_name FROM object_modifications WHERE form_key = @key", new { key = _fixture.KeyOf("ModGrip") }));
            Assert.Equal($"[\"{LoadedFixtureDatabase.MuzzleAttachPoint}\",\"{LoadedFixtureDatabase.GripAttachPoint}\"]",
                Scalar<string>("SELECT attach_parent_slots FROM object_modifications WHERE form_key = @key", new { key = _fixture.KeyOf("ModGrip") }));
        }

        [Fact]
        public async Task Reload_Statics_LeavesOtherTablesAndTheirRecordsRowsAlone()
        {
            Execute($"UPDATE lights SET radius = 1 WHERE form_key = '{_fixture.KeyOf("LampLight")}'");
            long placedBefore = Scalar<long>("SELECT COUNT(*) FROM placed_objects");
            long recordsOfOtherTypesBefore = Scalar<long>("SELECT COUNT(*) FROM records WHERE record_type <> 'STAT'");

            await Reload("statics");

            Assert.Equal(1.0, Scalar<double>("SELECT radius FROM lights"));
            Assert.Equal(placedBefore, Scalar<long>("SELECT COUNT(*) FROM placed_objects"));
            Assert.Equal(recordsOfOtherTypesBefore, Scalar<long>("SELECT COUNT(*) FROM records WHERE record_type <> 'STAT'"));
        }

        [Fact]
        public async Task Reload_Cells_RebuildsPlacedObjectsIdenticallyIncludingResolvedVisibility()
        {
            var before = Dump("SELECT * FROM placed_objects ORDER BY form_key");
            Execute("UPDATE placed_objects SET initially_hidden = 1, position_x = -1, scale = 9");
            Execute("DELETE FROM placed_teleports");

            await Reload("cells");

            Assert.Equal(before, Dump("SELECT * FROM placed_objects ORDER BY form_key"));
            Assert.Equal(2, Scalar<long>("SELECT COUNT(*) FROM placed_teleports"));
            Assert.Equal(1, Scalar<long>("SELECT COUNT(*) FROM landscapes"));
        }

        [Fact]
        public async Task Reload_Cells_KeepsCellRowsAndWorldspacePersistentFlag()
        {
            await Reload("cells");

            Assert.Equal(1, Scalar<long>("SELECT is_worldspace_persistent_cell FROM cells WHERE editor_id = 'FixtureWorldTopCell'"));
            Assert.Equal(3, Scalar<long>("SELECT COUNT(*) FROM cells"));
        }

        [Fact]
        public async Task Reload_CellsAndRegions_FillsTheDisplayNamesAndMapColumns()
        {
            Execute("UPDATE cells SET name = NULL");
            Execute("UPDATE regions SET name = NULL, map_priority = NULL");

            await Reload("cells", "regions");

            Assert.Equal(LoadedFixtureDatabase.InteriorName, Scalar<string>("SELECT name FROM cells WHERE form_key = @key", new { key = _fixture.KeyOf("FixtureInterior") }));
            Assert.Equal((LoadedFixtureDatabase.MapRegionName, (long)LoadedFixtureDatabase.MapRegionPriority),
                Scalar<(string, long)>("SELECT name, map_priority FROM regions WHERE form_key = @key", new { key = _fixture.KeyOf("MapRegion") }));
        }

        [Fact]
        public async Task Reload_CellsAndRegions_AddsTheColumnsAnOlderDatabaseLacks()
        {
            Execute("ALTER TABLE cells DROP COLUMN name");
            Execute("ALTER TABLE regions DROP COLUMN map_priority");

            await Reload("cells", "regions");

            Assert.Equal(LoadedFixtureDatabase.InteriorName, Scalar<string>("SELECT name FROM cells WHERE form_key = @key", new { key = _fixture.KeyOf("FixtureInterior") }));
            Assert.Equal((long)LoadedFixtureDatabase.MapRegionPriority, Scalar<long>("SELECT map_priority FROM regions WHERE form_key = @key", new { key = _fixture.KeyOf("MapRegion") }));
        }

        [Fact]
        public async Task Reload_NpcFactions_ReplacesTamperedRowsWithTheRecordLists()
        {
            var before = Dump("SELECT * FROM npc_factions ORDER BY npc, faction");
            Execute("DELETE FROM npc_factions");
            Execute("INSERT INTO npc_factions (npc, faction, rank) VALUES ('0FFFFF:Fixture.esm', '0FFFFE:Fixture.esm', 9)");

            await Reload("npc_factions");

            Assert.Equal(before, Dump("SELECT * FROM npc_factions ORDER BY npc, faction"));
            Assert.NotEmpty(before);
        }

        [Fact]
        public async Task Reload_MiscComponents_ReplacesTamperedRowsWithTheRecordLists()
        {
            var before = Dump("SELECT * FROM misc_components ORDER BY form_key, component");
            Execute("UPDATE misc_components SET count = 999");

            await Reload("misc_components");

            Assert.Equal(before, Dump("SELECT * FROM misc_components ORDER BY form_key, component"));
            Assert.NotEmpty(before);
        }

        [Fact]
        public async Task Reload_Items_AddsTheMarkerColumnAnOlderDatabaseLacks()
        {
            Execute("ALTER TABLE items DROP COLUMN is_marker");

            await Reload("items");

            Assert.Equal(1, Scalar<long>("SELECT is_marker FROM items WHERE form_key = @key", new { key = _fixture.KeyOf("MarkerMisc") }));
        }

        [Fact]
        public async Task Reload_Cells_AddsTheItemReferenceColumnsAnOlderDatabaseLacks()
        {
            var before = Dump("SELECT form_key, item_count, owner, leveled_item FROM placed_objects ORDER BY form_key");
            Execute("ALTER TABLE placed_objects DROP COLUMN item_count");
            Execute("ALTER TABLE placed_objects DROP COLUMN owner");
            Execute("ALTER TABLE placed_objects DROP COLUMN leveled_item");

            await Reload("cells");

            Assert.Equal(before, Dump("SELECT form_key, item_count, owner, leveled_item FROM placed_objects ORDER BY form_key"));
            Assert.Equal(_fixture.KeyOf("CellFaction"), Scalar<string>("SELECT owner FROM placed_objects WHERE form_key = @key", new { key = _fixture.KeyOf("CellOwnedRef") }));
        }

        [Fact]
        public async Task Reload_Cells_AddsTheLockColumnsAnOlderDatabaseLacks()
        {
            var before = Dump("SELECT form_key, lock_level, lock_key, lock_flags FROM placed_objects ORDER BY form_key");
            Execute("ALTER TABLE placed_objects DROP COLUMN lock_level");
            Execute("ALTER TABLE placed_objects DROP COLUMN lock_key");
            Execute("ALTER TABLE placed_objects DROP COLUMN lock_flags");

            await Reload("cells");

            Assert.Equal(before, Dump("SELECT form_key, lock_level, lock_key, lock_flags FROM placed_objects ORDER BY form_key"));
            Assert.Equal((long)LoadedFixtureDatabase.FixtureLockLevel, Scalar<long>("SELECT lock_level FROM placed_objects WHERE form_key = @key", new { key = _fixture.KeyOf("KeyLockedRef") }));
        }

        [Fact]
        public async Task Reload_Cells_AddsTheOwnerRankColumnAnOlderDatabaseLacks()
        {
            Execute("ALTER TABLE placed_objects DROP COLUMN owner_rank");

            await Reload("cells");

            Assert.Equal((long)LoadedFixtureDatabase.RefOwnerRank, Scalar<long>("SELECT owner_rank FROM placed_objects WHERE form_key = @key", new { key = _fixture.KeyOf("RankedRef") }));
        }

        [Fact]
        public async Task Reload_Containers_AddsTheTakeAllSoundAndFilterListColumnsAnOlderDatabaseLacks()
        {
            Execute("ALTER TABLE containers DROP COLUMN take_all_sound");
            Execute("ALTER TABLE containers DROP COLUMN filter_list");

            await Reload("containers");

            Assert.Equal(_fixture.KeyOf("ContainerFilterList"), Scalar<string>("SELECT filter_list FROM containers WHERE form_key = @key", new { key = _fixture.KeyOf("ExtrasContainer") }));
        }

        [Fact]
        public async Task Reload_LeveledItems_AddsTheChanceNoneGlobalAndMaxCountColumnsAnOlderDatabaseLacks()
        {
            var before = Dump("SELECT form_key, chance_none_global, max_count, entries FROM leveled_items ORDER BY form_key");
            Execute("ALTER TABLE leveled_items DROP COLUMN chance_none_global");
            Execute("ALTER TABLE leveled_items DROP COLUMN max_count");

            await Reload("leveled_items");

            Assert.Equal(before, Dump("SELECT form_key, chance_none_global, max_count, entries FROM leveled_items ORDER BY form_key"));
            Assert.Equal((long)LoadedFixtureDatabase.ListMaxCount, Scalar<long>("SELECT max_count FROM leveled_items WHERE form_key = @key", new { key = _fixture.KeyOf("ExtendedLeveledList") }));
        }

        [Fact]
        public async Task Reload_FailureInsideJob_RollsBackToThePreviousContents()
        {
            Execute("INSERT INTO records (form_key, record_type, editor_id, source_plugin) VALUES ('0FFFFF:Fixture.esm', 'STAT', 'Stale', 'Fixture.esm')");
            Execute("INSERT INTO statics (form_key, editor_id, model_path) VALUES ('0FFFFF:Fixture.esm', 'Stale', 'stale.nif')");
            Execute("CREATE TRIGGER reject_inserts BEFORE INSERT ON statics BEGIN SELECT RAISE(ABORT, 'rejected for the test'); END");
            long staticsBefore = Scalar<long>("SELECT COUNT(*) FROM statics");

            var error = await Assert.ThrowsAsync<SqliteException>(() => Reload("statics"));

            Assert.Contains("rejected for the test", error.Message);
            Assert.Equal(staticsBefore, Scalar<long>("SELECT COUNT(*) FROM statics"));
            Assert.Equal(1, Scalar<long>("SELECT COUNT(*) FROM records WHERE form_key = '0FFFFF:Fixture.esm'"));
        }

        [Fact]
        public async Task Reload_MissingDatabase_ThrowsNamingThePath()
        {
            string missing = Path.Combine(_directory.Path, "absent.db");

            var error = await Assert.ThrowsAsync<MissingDatabaseException>(() =>
                new ESMLoader(missing) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(_fixture.EsmPath, TableReloadPlan.Create(["statics"]), TestContext.Current.CancellationToken));

            Assert.Contains(missing, error.Message);
            Assert.False(File.Exists(missing));
        }

        [Fact]
        public async Task Reload_MaterialSwaps_RestoresSwapStubAndReturnsWithoutSynthesisWhenRootsAreMissing()
        {
            Execute("DELETE FROM material_swaps");

            await Reload("material_swaps");

            Assert.Equal("RedSwap", Scalar<string>("SELECT editor_id FROM material_swaps"));
        }

        [Fact]
        public async Task Reload_RacesArmorsWeaponsAndArmorAddons_RestoresTheSelfAnimationTables()
        {
            var before = new[] { "race_subgraphs ORDER BY race, ordinal", "armor_addon_links ORDER BY armor, ordinal", "armor_addons ORDER BY form_key", "races ORDER BY form_key", "weapons ORDER BY form_key" }
                .ToDictionary(query => query, query => Dump($"SELECT * FROM {query}"));
            Assert.NotEmpty(before["race_subgraphs ORDER BY race, ordinal"]);
            Execute("DELETE FROM race_subgraphs");
            Execute("DELETE FROM armor_addon_links");
            Execute("UPDATE armor_addons SET male_model = 'tampered.nif', race = NULL");
            Execute("UPDATE weapons SET fp_model_path = 'tampered.nif', equip_sound = NULL");
            Execute("UPDATE races SET behavior_graph = NULL, template_race = NULL");

            await Reload("races", "armors", "weapons", "armor_addons");

            Assert.All(before, entry => Assert.Equal(entry.Value, Dump($"SELECT * FROM {entry.Key}")));
        }

        [Fact]
        public void ReloadPlan_ForRaces_IncludesTheSubgraphTable()
        {
            Assert.Contains("race_subgraphs", TableReloadPlan.Create(["races"]).Tables);
            Assert.Contains("armor_addon_links", TableReloadPlan.Create(["armors"]).Tables);
            Assert.Contains("RACE", TableReloadPlan.Create(["race_subgraphs"]).RecordTypes);
        }
    }
}
