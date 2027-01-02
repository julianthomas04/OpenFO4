using AssetConverter.Audio;
using Microsoft.Data.Sqlite;

namespace AssetConverter
{
    /// <summary>
    /// The tables of the database that are filled from the game's archives and not from the plugin. <c>esm-only --tables</c> accepts their
    /// names next to the ESM tables and refills each one in the existing database: reading comes first (<see cref="Prepare"/>), the write is kept for last.
    /// </summary>
    internal static class ArchiveTables
    {
        internal static Func<bool>? PrepareArchiveTable(string table, string dbPath, string fo4Location,
            ReportReloadError failReload, Func<string, string, Action<string>>? prepare = null)
        {
            if (!File.Exists(dbPath)) { failReload($"No database at {dbPath}; run esm-only without --tables first."); return null; }
            Action<string> write;
            try { write = (prepare ?? Prepare)(table, Path.Combine(fo4Location, "Data")); }
            catch (Exception e) when (e is IOException or ConversionStepException)
            {
                failReload($"Table {table} could not be read from the game's archives: {e.Message}");
                return null;
            }
            return () =>
            {
                try
                {
                    write(dbPath);
                    Console.WriteLine($"Table {table} refilled in {dbPath}");
                    return true;
                }
                catch (Exception e) when (e is IOException or SqliteException)
                {
                    failReload($"Table {table} could not be written: {e.Message}");
                    return false;
                }
            };
        }

        private static readonly Dictionary<string, Func<string, Action<string>>> Readers = new(StringComparer.Ordinal)
        {
            ["voice_files"] = gameDataDirectory =>
            {
                var scan = VoiceFiles.Scan(gameDataDirectory);
                return dbPath => VoiceFiles.WriteScan(dbPath, scan);
            },
        };

        public static IReadOnlyList<string> Names { get; } = [.. Readers.Keys.Order(StringComparer.Ordinal)];

        /// <returns>The requested names that are ESM tables (or unknown) and, in request order without duplicates, those that are archive tables.</returns>
        public static (IReadOnlyList<string> Esm, IReadOnlyList<string> Archive) Split(IEnumerable<string> requested)
        {
            var names = requested.ToList();
            return ([.. names.Where(name => !Readers.ContainsKey(name))], [.. names.Where(Readers.ContainsKey).Distinct()]);
        }

        /// <summary>Reads and checks everything <paramref name="table"/> is made of in the game's archives, without touching a database.</summary>
        /// <returns>The write that replaces the table in the database at the path it is given.</returns>
        public static Action<string> Prepare(string table, string gameDataDirectory) => Readers[table](gameDataDirectory);
    }
}
