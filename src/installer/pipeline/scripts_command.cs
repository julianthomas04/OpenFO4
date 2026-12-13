using AssetConverter.Scripts;
using AssetConverter.UiLayout;
using Microsoft.Data.Sqlite;

namespace AssetConverter.Pipeline
{
    /// <summary>
    /// The dev subcommand <c>scripts-only</c>: converts the <c>scripts</c> asset group again against an existing install and touches nothing else.
    /// The group leaves the ownership marker before its folder is purged, the compiled scripts are extracted, the script tables (created where the
    /// database lacks them) are refilled in one transaction, and the marker records the group at its current revision once both are complete. A
    /// failure leaves the group out of the marker, so the next install converts it again, and the script tables as they were: the previous rows,
    /// or none at all where the run created them. Exit code 0 means every record's script data was read, <see cref="ExitUnreadableRecords"/> that
    /// the install is complete but the records listed in the summary are missing from the tables, 1 that the run failed.
    /// </summary>
    internal static class ScriptsCommand
    {
        public const string Name = "scripts-only";
        public const int ExitUnreadableRecords = 3;

        public static string Usage =>
            $"Usage: {Name} [{LaunchArguments.InstallDirectoryFlag} <folder>] [{LaunchArguments.GameDirectoryFlag} <folder>] (exit code {ExitUnreadableRecords}: finished, some records unreadable)";

        /// <returns>The exit code of the command; the error is written to <paramref name="error"/>.</returns>
        public static int Run(InstallLocations paths, MemoryBudget memory, TextWriter error, CancellationToken ct = default)
        {
            IReadOnlyList<string> createdTables = [];
            bool filled = false;
            try
            {
                if (!File.Exists(paths.DatabasePath))
                    throw new MissingDatabaseException($"No database at {paths.DatabasePath}; {Name} runs against an existing install.");
                var strings = StringTables.Extract(paths.Fo4Location, paths.StagingRoot, GameLanguage.Resolve(paths.Fo4Location, paths.SettingsDirectory));
                createdTables = ScriptTables.Missing(paths.DatabasePath);
                paths.WithdrawGroup(AssetGroup.Scripts);
                GroupPurge.Purge(AssetGroup.Scripts, paths, ct: ct);
                var summary = ScriptInstall.RunAsync(paths, strings, memory, ct: ct).GetAwaiter().GetResult();
                filled = true;
                paths.RecordGroupAtCurrentRevision(AssetGroup.Scripts);
                if (summary.Unreadable.Count == 0)
                    return InstallSession.ExitSucceeded;
                error.WriteLine($"WARNING: {summary.Unreadable.Count:N0} records whose script data could not be read are missing from the script tables (listed in the summary above).");
                return ExitUnreadableRecords;
            }
            catch (SqliteException ex)
            {
                error.WriteLine($"ERROR: database error, the script tables were rolled back: {ex.Message}");
                return InstallSession.ExitFailed;
            }
            catch (Exception ex) when (ex is MissingDatabaseException or MissingTableException or ConversionStepException
                or IOException or UnauthorizedAccessException or InvalidOperationException or InvalidDataException)
            {
                error.WriteLine($"ERROR: {ex.Message}");
                return InstallSession.ExitFailed;
            }
            finally
            {
                if (!filled)
                    DropCreatedTables(paths, createdTables, error);
            }
        }

        private static void DropCreatedTables(InstallLocations paths, IReadOnlyList<string> tables, TextWriter error)
        {
            try
            {
                ScriptTables.Drop(paths.DatabasePath, tables);
            }
            catch (SqliteException ex)
            {
                error.WriteLine($"ERROR: the script tables this run created could not be removed again: {ex.Message}");
            }
        }
    }
}
