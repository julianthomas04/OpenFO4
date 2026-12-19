using AssetConverter.Pipeline;

namespace AssetConverter.Scripts
{
    /// <summary>
    /// The work of the <c>scripts</c> asset group against an install whose database exists: the compiled scripts of every archive into
    /// <c>assets\scripts</c>, then the script tables refilled from <c>Fallout4.esm</c> in one transaction, so a failure leaves the previous rows.
    /// The caller purges the scripts folder first.
    /// </summary>
    internal static class ScriptInstall
    {
        /// <param name="strings">The installed language's string tables, which the localized plugin is opened with.</param>
        /// <param name="progressPhase">Ticked once per compiled script and once for the tables.</param>
        /// <exception cref="MissingDatabaseException">The install has no database.</exception>
        /// <exception cref="FileNotFoundException">The game's Fallout4.esm is missing.</exception>
        public static async Task<ScriptInstallSummary> RunAsync(InstallLocations paths, StringTableSet strings, MemoryBudget memory,
            int progressPhase = -1, CancellationToken ct = default)
        {
            if (!File.Exists(paths.DatabasePath))
                throw new MissingDatabaseException($"No database at {paths.DatabasePath}; the script tables are filled into an existing database.");
            if (!File.Exists(paths.GameEsm))
                throw new FileNotFoundException($"{paths.GameEsm} not found; the script data cannot be read.", paths.GameEsm);

            var extraction = ScriptExtraction.Scan(paths.GameDataDirectory, ScriptArchiveOrder.PluginOrder(paths.Fo4Location));
            Progress.InstallProgress.AddTotal(progressPhase, extraction.FileCount + 1);
            Progress.InstallProgress.SealTotal(progressPhase);
            Console.WriteLine($"Extracting {extraction.FileCount:N0} compiled scripts from {extraction.Sources.Count} sources into {paths.ScriptsOut}...");
            var written = extraction.Extract(paths.ScriptsOut, memory, progressPhase, ct);

            var log = new ScriptReadLog();
            var loader = new ESMLoader(paths.DatabasePath) { Strings = strings, Memory = memory };
            await loader.ReloadTablesAsync(paths.GameEsm, TableReloadPlan.ForJobs(ScriptDataJobs.Create(log)), ct).ConfigureAwait(false);
            Progress.InstallProgress.Tick(progressPhase);

            var summary = ScriptInstallSummary.Collect(paths.DatabasePath, paths.ScriptsOut, written, log);
            summary.Print(Console.Out);
            return summary;
        }
    }
}
