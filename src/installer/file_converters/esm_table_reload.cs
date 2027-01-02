using AssetConverter.Audio;
using AssetConverter.Pipeline;
using AssetConverter.UiLayout;
using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    internal delegate void PreloadTextureIndex(string stagingRoot, string texturesOutputDirectory);
    internal delegate bool RunReloadPostStep(string stepName, string retryHint, Action step);
    internal delegate void ReportReloadError(string errorMessage);
    internal delegate string ResolveLanguage(string gameDirectory, string settingsDirectory);
    internal delegate string ResolveEsmPath(string stagingRoot, string gameDirectory);
    internal delegate Func<bool>? PrepareArchiveTable(string tableName, ReportReloadError reportError);
    internal delegate EsmReloadOutcome ReloadSelectedTables(TableReloadPlan plan, string esmSourcePath, ReportReloadError reportError);
    internal delegate int RunVoiceFiles(string databasePath, string gameDataDirectory);
    internal sealed record EsmOnlyServices(Action StageMaterials, Func<string> ResolveEsmSourcePath,
        PrepareArchiveTable PrepareArchiveTable, ReloadSelectedTables ReloadEsmTables);
    internal sealed record AddnOnlyServices(Func<string> ResolveEsmSourcePath, ReloadSelectedTables ReloadEsmTables);

    internal static class InstallerTableReload
    {
        internal static void FailReload(string message, TextWriter error)
        {
            error.WriteLine(message);
            Environment.ExitCode = 1;
        }

        internal static void RunConversionCommand(Func<bool> convert, Func<TextWriter> error)
        {
            try { convert(); }
            catch (ConversionStepException ex)
            {
                error().WriteLine($"ERROR: {ex.Message}");
                Environment.ExitCode = InstallSession.ExitFailed;
            }
        }

        internal static int RunAddnOnly(InstallLocations locations, string settingsDirectory, Lazy<MemoryBudget> memory,
            TextWriter error, ResolveEsmPath resolveEsmPath, PreloadTextureIndex preloadTextureIndex,
            RunReloadPostStep runReloadPostStep, AddnOnlyServices? services = null)
        {
            var plan = TableReloadPlan.Create(["addon_nodes"]);
            string dbPath = Path.Combine(locations.DataOut, "data.db");
            string stagingRoot = locations.StagingRoot;
            string fo4Location = locations.Fo4Location;
            var effects = services ?? new AddnOnlyServices(
                () => resolveEsmPath(stagingRoot, fo4Location),
                (selected, source, report) => ReloadEsmTables(selected, dbPath, source, fo4Location, settingsDirectory,
                    stagingRoot, locations.TexturesOut, locations.MeshesOut, memory.Value, report, preloadTextureIndex, runReloadPostStep));
            void ReportFailure(string message) => FailReload(message, error);

            effects.ReloadEsmTables(plan, effects.ResolveEsmSourcePath(), ReportFailure);
            return Environment.ExitCode;
        }

        internal static int RunVoiceFilesOnly(InstallLocations locations, RunVoiceFiles? voiceFiles = null)
        {
            (voiceFiles ?? VoiceFiles.RunOnGame)(Path.Combine(locations.DataOut, "data.db"), Path.Combine(locations.Fo4Location, "Data"));
            return Environment.ExitCode;
        }

        internal static int RunEsmOnly(string[] args, InstallLocations locations, string settingsDirectory,
            Lazy<MemoryBudget> memory, TextWriter output, TextWriter error, ResolveEsmPath resolveEsmPath,
            PreloadTextureIndex preloadTextureIndex, RunReloadPostStep runReloadPostStep, EsmOnlyServices? services = null)
        {
            if (!EsmOnlyArguments.TryParse(args, out string? tablesCsv))
            {
                error.WriteLine("Usage: esm-only [--tables <table>[,<table>...]]");
                Environment.ExitCode = 1;
                return Environment.ExitCode;
            }

            void ReportFailure(string message) => FailReload(message, error);

            TableSelection? selection = null;
            if (tablesCsv != null)
            {
                try { selection = TableSelection.Create(EsmOnlyArguments.SplitTables(tablesCsv)); }
                catch (TableSelectionException e) { ReportFailure(e.Message); return Environment.ExitCode; }
            }

            string dbPath = Path.Combine(locations.DataOut, "data.db");
            string stagingRoot = locations.StagingRoot;
            string fo4Location = locations.Fo4Location;
            string texturesOut = locations.TexturesOut;
            string meshesOut = locations.MeshesOut;
            Action stageMaterials = () => new PipelineStages(locations, memory.Value, CancellationToken.None).EnsureStagedMaterials();
            var effects = services ?? new EsmOnlyServices(
                stageMaterials,
                () => resolveEsmPath(stagingRoot, fo4Location),
                (table, report) => ArchiveTables.PrepareArchiveTable(table, dbPath, fo4Location, report),
                (plan, source, report) => ReloadEsmTables(plan, dbPath, source, fo4Location, settingsDirectory,
                    stagingRoot, texturesOut, meshesOut, memory.Value, report, preloadTextureIndex, runReloadPostStep));

            if (selection != null)
            {
                // Each table group has its own transaction because the ESM reload owns its connection, so one transaction cannot span both.
                selection.Refill(
                    effects.StageMaterials,
                    table => effects.PrepareArchiveTable(table, ReportFailure),
                    plan => effects.ReloadEsmTables(plan, effects.ResolveEsmSourcePath(), ReportFailure),
                    error);
                return Environment.ExitCode;
            }

            effects.StageMaterials();
            string esmSource = effects.ResolveEsmSourcePath();
            if (File.Exists(dbPath))
            {
                output.WriteLine("Deleting existing database for fresh rebuild...");
                File.Delete(dbPath);
                foreach (var aux in new[] { dbPath + "-shm", dbPath + "-wal" })
                    if (File.Exists(aux)) File.Delete(aux);
            }
            if (!Directory.Exists(Path.Combine(stagingRoot, "textures")))
                PaletteBaker.SourceTexturesOverride = texturesOut;
            preloadTextureIndex(stagingRoot, texturesOut);
            ESMLoader loader = new(dbPath, materialsRoot: stagingRoot, texturesOut: texturesOut)
            {
                Strings = StringTables.Extract(fo4Location, stagingRoot, GameLanguage.Resolve(fo4Location, settingsDirectory)),
                Memory = memory.Value,
            };
            RunConversionCommand(() =>
            {
                loader.LoadESM(esmSource);
                ModcSwapSynthesizer.Run(dbPath, meshesOut, stagingRoot, texturesOut);
                LodWaterStage.Run(Path.Combine(fo4Location, "Data"), dbPath);
                LodBackfill.Run(dbPath, meshesOut);
                DoorTriggerBounds.RunOnGame(dbPath, Path.Combine(fo4Location, "Data"));
                SoundFileLoops.RunOnGame(dbPath, Path.Combine(fo4Location, "Data"));
                VoiceFiles.RunOnGame(dbPath, Path.Combine(fo4Location, "Data"));
                ModelPathNormalizer.Run(dbPath);
                output.WriteLine($"Database rebuilt at {dbPath}");
                return true;
            }, () => error);
            return Environment.ExitCode;
        }

        internal static EsmReloadOutcome ReloadEsmTables(TableReloadPlan plan, string dbPath, string esmSource,
            string fo4Location, string settingsDirectory, string stagingRoot, string texturesOut, string meshesOut,
            MemoryBudget memory, ReportReloadError failReload, PreloadTextureIndex preloadTextureIndex,
            RunReloadPostStep runReloadPostStep, ResolveLanguage? resolveLanguage = null)
        {
            if (!File.Exists(esmSource)) { failReload($"Fallout4.esm not found at {esmSource}."); return EsmReloadOutcome.Failed; }

            if (plan.ReloadsMaterialSwaps)
            {
                if (!Directory.Exists(Path.Combine(stagingRoot, "textures")))
                    PaletteBaker.SourceTexturesOverride = texturesOut;
                preloadTextureIndex(stagingRoot, texturesOut);
            }

            ESMLoader loader = new(dbPath, materialsRoot: stagingRoot, texturesOut: texturesOut)
            {
                Strings = StringTables.Extract(fo4Location, stagingRoot, (resolveLanguage ?? GameLanguage.Resolve)(fo4Location, settingsDirectory)),
                Memory = memory,
            };
            try { loader.ReloadTablesAsync(esmSource, plan).GetAwaiter().GetResult(); }
            catch (Exception e) when (e is MissingDatabaseException or MissingTableException) { failReload(e.Message); return EsmReloadOutcome.Failed; }
            catch (SqliteException e)
            {
                failReload($"Database error, the transaction was rolled back and the previous data is intact: {e.Message}");
                return EsmReloadOutcome.Failed;
            }

            // These run on their own connections after the commit, so a failure leaves
            // the reloaded tables in place but the post-step undone.
            if (plan.ReloadsMaterialSwaps &&
                !runReloadPostStep("MODC synthesis", "rerun `esm-only --tables material_swaps` to retry",
                    () => ModcSwapSynthesizer.Run(dbPath, meshesOut, stagingRoot, texturesOut))) return EsmReloadOutcome.CommittedWithFailedPostStep;
            if (plan.Tables.Contains("doors") &&
                !runReloadPostStep("door trigger bounds", "rerun `esm-only --tables doors` to retry",
                    () => DoorTriggerBounds.RunOnGame(dbPath, Path.Combine(fo4Location, "Data")))) return EsmReloadOutcome.CommittedWithFailedPostStep;
            if (plan.Tables.Contains("statics") &&
                !runReloadPostStep("LOD backfill", "rerun `esm-only --tables statics` to retry",
                    () => LodBackfill.Run(dbPath, meshesOut))) return EsmReloadOutcome.CommittedWithFailedPostStep;
            if (!runReloadPostStep("path normalization", "rerun `normalize-paths` to retry",
                    () => ModelPathNormalizer.Run(dbPath, plan.Tables))) return EsmReloadOutcome.CommittedWithFailedPostStep;
            Console.WriteLine($"Tables reloaded in {dbPath}: {string.Join(", ", plan.Tables)}");
            return EsmReloadOutcome.Complete;
        }
    }

    public sealed class TableSelectionException : Exception
    {
        public TableSelectionException(string message) : base(message) { }
    }

    public sealed class MissingDatabaseException : Exception
    {
        public MissingDatabaseException(string message) : base(message) { }
    }

    public sealed class MissingTableException : Exception
    {
        public MissingTableException(string message) : base(message) { }
    }

    /// <summary>
    /// The set of import jobs needed to re-fill a table selection. Tables that
    /// share a processor are inseparable (the processor fills all of them), so
    /// the selection is expanded to the closure of jobs touching a selected table.
    /// </summary>
    public sealed class TableReloadPlan
    {
        internal IReadOnlyList<RecordJob> Jobs { get; }
        public IReadOnlyList<string> Requested { get; }
        public IReadOnlyList<string> Tables { get; }
        public IReadOnlyList<string> RecordTypes { get; }

        public bool NeedsRawScans => Jobs.Any(j => j.NeedsRawScans);
        public bool ReloadsMaterialSwaps => Tables.Contains("material_swaps");

        private TableReloadPlan(IReadOnlyList<string> requested, IReadOnlyList<RecordJob> jobs)
        {
            Requested = requested;
            Jobs = jobs;
            Tables = jobs.SelectMany(j => j.Tables).Distinct().Order(StringComparer.Ordinal).ToList();
            RecordTypes = jobs.SelectMany(j => j.RecordTypes).Distinct().ToList();
        }

        /// <summary>The plan that re-fills every table of <paramref name="jobs"/>, jobs outside <see cref="ESMLoader.AllJobs"/> included.</summary>
        internal static TableReloadPlan ForJobs(IReadOnlyList<RecordJob> jobs) =>
            new(jobs.SelectMany(job => job.Tables).Distinct().ToList(), jobs);

        public static IReadOnlyList<string> ValidTables { get; } =
            ESMLoader.AllJobs.SelectMany(j => j.Tables).Distinct().Order(StringComparer.Ordinal).ToList();

        public static TableReloadPlan Create(IReadOnlyCollection<string> requested)
        {
            string valid = string.Join(", ", ValidTables.Concat(ArchiveTables.Names).Order(StringComparer.Ordinal));
            if (requested.Count == 0)
                throw new TableSelectionException($"No tables given. Valid tables: {valid}");

            var unknown = requested.Where(t => !ValidTables.Contains(t)).ToList();
            if (unknown.Count > 0)
                throw new TableSelectionException(
                    $"Unknown table(s): {string.Join(", ", unknown)}. Valid tables: {valid}");

            var tables = new HashSet<string>(requested, StringComparer.Ordinal);
            var picked = new bool[ESMLoader.AllJobs.Count];
            bool grew;
            do
            {
                grew = false;
                for (int i = 0; i < picked.Length; i++)
                {
                    if (picked[i] || !ESMLoader.AllJobs[i].Tables.Any(tables.Contains)) continue;
                    picked[i] = true;
                    tables.UnionWith(ESMLoader.AllJobs[i].Tables);
                    grew = true;
                }
            } while (grew);

            var jobs = ESMLoader.AllJobs.Where((_, i) => picked[i]).ToList();
            return new TableReloadPlan(requested.Distinct().ToList(), jobs);
        }
    }

    public partial class ESMLoader
    {
        /// <summary>
        /// Re-fills only the planned tables of an existing database inside one
        /// transaction: a failure rolls back to the previous contents.
        /// </summary>
        public async Task ReloadTablesAsync(string esmPath, TableReloadPlan plan, CancellationToken ct = default)
        {
            _ct = ct;
            _progressPhase = -1;
            if (!File.Exists(_dbPath))
                throw new MissingDatabaseException($"No database at {_dbPath}; run esm-only without --tables first.");

            var expanded = plan.Tables.Except(plan.Requested).ToList();
            Console.WriteLine($"Reloading tables: {string.Join(", ", plan.Requested)}");
            if (expanded.Count > 0)
                Console.WriteLine($"  Also reloaded because they share a processor: {string.Join(", ", expanded)}");

            using var memory = await Memory.ReserveAsync(MemoryEstimates.EsmImportBytes, ct).ConfigureAwait(false);
            await EsmTiming.RunReportedAsync(() => ReloadPlannedTablesAsync(esmPath, plan)).ConfigureAwait(false);
        }

        private async Task ReloadPlannedTablesAsync(string esmPath, TableReloadPlan plan)
        {
            using var dbManager = new DatabaseManager(_dbPath);
            await dbManager.InitializeAsync(bulkLoad: false);
            var conn = dbManager.Connection;
            await EnsureTablesExistAsync(conn, plan.Tables);

            using var file = OpenPlugin(esmPath);

            Task<RawScans>? rawScansTask = plan.NeedsRawScans
                ? Task.Run(() => ScanRawEsm(esmPath, ReadFailures), _ct)
                : null;
            var context = new ImportContext(file, rawScansTask);

            await conn.ExecuteAsync("PRAGMA foreign_keys = OFF");
            using (var transaction = conn.BeginTransaction())
            {
                await ClearTablesAsync(conn, transaction, plan);
                foreach (var job in plan.Jobs)
                {
                    _ct.ThrowIfCancellationRequested();
                    using (EsmTiming.MeasurePhase("reload.job." + job.Label))
                        await job.Run(this, context, conn, transaction);
                }

                if (plan.Tables.Contains("object_modifications"))
                    await WeaponModJson.ResolveAttachPointNamesAsync(conn, transaction);

                if (plan.ReloadsMaterialSwaps)
                {
                    var rawScans = await (rawScansTask
                        ?? throw new InvalidOperationException("Material swap reload requires raw ESM scans that were not scheduled."));
                    InsertBaseMaterialSwaps(conn, transaction, rawScans.BaseSwaps);
                }

                using (EsmTiming.Measure("reload.commit"))
                    transaction.Commit();
            }

            await dbManager.FinalizePartialReloadAsync();
            await ReportRowCountsAsync(conn, plan.Tables);
            ReadFailures.WriteSummaryAndReset(Console.Out);
        }

        private static async Task EnsureTablesExistAsync(SqliteConnection conn, IReadOnlyList<string> tables)
        {
            var existing = (await conn.QueryAsync<string>("SELECT name FROM sqlite_master WHERE type = 'table'")).ToHashSet();
            var missing = tables.Where(t => !existing.Contains(t)).ToList();
            if (missing.Count > 0)
                throw new MissingTableException(
                    $"Database {conn.DataSource} lacks table(s) {string.Join(", ", missing)} even after applying the schema.");
        }

        private static async Task ClearTablesAsync(SqliteConnection conn, SqliteTransaction transaction, TableReloadPlan plan)
        {
            foreach (var table in plan.Tables)
            {
                int rows = await conn.ExecuteAsync($"DELETE FROM {table}", transaction: transaction);
                Console.WriteLine($"  Cleared {table} ({rows} rows)");
            }
            if (plan.RecordTypes.Count == 0) return;
            int records = await conn.ExecuteAsync(
                "DELETE FROM records WHERE record_type IN @Types", new { Types = plan.RecordTypes }, transaction);
            Console.WriteLine($"  Cleared {records} records rows ({string.Join(", ", plan.RecordTypes)})");
        }

        private static async Task ReportRowCountsAsync(SqliteConnection conn, IReadOnlyList<string> tables)
        {
            foreach (var table in tables)
                Console.WriteLine($"  {table}: {await conn.ExecuteScalarAsync<long>($"SELECT COUNT(*) FROM {table}")} rows");
        }
    }
}
