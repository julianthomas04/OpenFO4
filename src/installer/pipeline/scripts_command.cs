using AssetConverter.Scripts;
using AssetConverter.UiLayout;
using Microsoft.Data.Sqlite;

namespace AssetConverter.Pipeline
{
    /// <summary>
    /// The dev subcommand <c>scripts-only</c>: converts the <c>scripts</c> asset group again against an existing install and touches nothing else.
    /// The group leaves the ownership marker before its folder is purged, the compiled scripts are extracted, the script tables (created where the
    /// database lacks them) are refilled in one transaction, and the marker records the group at its current revision once both are complete. A
    /// failure leaves the group out of the marker, so the next install converts it again, and the script tables as they were.
    /// </summary>
    internal static class ScriptsCommand
    {
        public const string Name = "scripts-only";

        public static string Usage =>
            $"Usage: {Name} [{LaunchArguments.InstallDirectoryFlag} <folder>] [{LaunchArguments.GameDirectoryFlag} <folder>]";

        /// <returns>The exit code of the command; the error is written to <paramref name="error"/>.</returns>
        public static int Run(InstallLocations paths, MemoryBudget memory, TextWriter error, CancellationToken ct = default)
        {
            try
            {
                if (!File.Exists(paths.DatabasePath))
                    throw new MissingDatabaseException($"No database at {paths.DatabasePath}; {Name} runs against an existing install.");
                var strings = StringTables.Extract(paths.Fo4Location, paths.StagingRoot, GameLanguage.Resolve(paths.Fo4Location, paths.SettingsDirectory));
                paths.WithdrawGroup(AssetGroup.Scripts);
                GroupPurge.Purge(AssetGroup.Scripts, paths, ct: ct);
                ScriptInstall.RunAsync(paths, strings, memory, ct: ct).GetAwaiter().GetResult();
                paths.RecordGroupAtCurrentRevision(AssetGroup.Scripts);
                return InstallSession.ExitSucceeded;
            }
            catch (SqliteException ex)
            {
                error.WriteLine($"ERROR: database error, the script tables were rolled back and keep their previous rows: {ex.Message}");
                return InstallSession.ExitFailed;
            }
            catch (Exception ex) when (ex is MissingDatabaseException or MissingTableException or ConversionStepException
                or IOException or UnauthorizedAccessException or InvalidOperationException or InvalidDataException)
            {
                error.WriteLine($"ERROR: {ex.Message}");
                return InstallSession.ExitFailed;
            }
        }
    }
}
