using Dapper;
using Microsoft.Data.Sqlite;

namespace AssetConverter.Scripts
{
    /// <summary>The script tables of an existing database: which of them it lacks, and taking back the ones a failed run created.</summary>
    internal static class ScriptTables
    {
        /// <exception cref="SqliteException">The database cannot be read.</exception>
        public static IReadOnlyList<string> Missing(string databasePath)
        {
            using var connection = Open(databasePath);
            var existing = connection.Query<string>("SELECT name FROM sqlite_master WHERE type = 'table'").ToHashSet();
            return [.. ScriptDataJobs.Tables.Where(table => !existing.Contains(table))];
        }

        /// <summary>Drops <paramref name="tables"/>, which a run created and failed to fill, so the database does not look as if it held script data of zero rows.</summary>
        /// <exception cref="SqliteException">The tables cannot be dropped.</exception>
        public static void Drop(string databasePath, IReadOnlyList<string> tables)
        {
            if (tables.Count == 0) return;
            using var connection = Open(databasePath);
            foreach (string table in tables)
                connection.Execute($"DROP TABLE IF EXISTS {table}");
        }

        private static SqliteConnection Open(string databasePath)
        {
            var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = databasePath, Mode = SqliteOpenMode.ReadWrite, Pooling = false }.ToString());
            connection.Open();
            return connection;
        }
    }
}
