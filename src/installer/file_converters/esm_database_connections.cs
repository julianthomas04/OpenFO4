using Microsoft.Data.Sqlite;

namespace AssetConverter
{
    /// <summary>
    /// The connection strings the installer opens the ESM database with. Microsoft.Data.Sqlite pools connections per
    /// connection string, so the string is also the key <see cref="ReleasePooled"/> needs to find them again.
    /// </summary>
    internal static class EsmDatabaseConnections
    {
        /// <summary>The long-lived main connection of <see cref="DatabaseManager"/>.</summary>
        public static string ManagerConnectionString(string dbPath) => new SqliteConnectionStringBuilder
        {
            DataSource = dbPath,
            Mode = SqliteOpenMode.ReadWriteCreate,
            Cache = SqliteCacheMode.Shared
        }.ToString();

        /// <summary>The private-cache connection of a parallel worker group, which avoids SQLITE_LOCKED under shared-cache and WAL.</summary>
        public static string WorkerConnectionString(string dbPath) => new SqliteConnectionStringBuilder
        {
            DataSource = dbPath,
            Mode = SqliteOpenMode.ReadWrite,
            Cache = SqliteCacheMode.Default
        }.ToString();

        /// <summary>The connection of the single-pass write steps that run after the load on an existing database.</summary>
        public static string ReadWriteConnectionString(string dbPath) => new SqliteConnectionStringBuilder
        {
            DataSource = dbPath,
            Mode = SqliteOpenMode.ReadWrite
        }.ToString();

        /// <summary>
        /// Closes the pooled connections that keep <paramref name="dbPath"/> open, so the file can be deleted. Only this
        /// database's pools are cleared: <see cref="SqliteConnection.ClearAllPools"/> also disposes connections another
        /// database is just being handed out, which fails that database's owner with an <see cref="ObjectDisposedException"/>.
        /// </summary>
        public static void ReleasePooled(string dbPath)
        {
            foreach (var connectionString in new[] { ManagerConnectionString(dbPath), WorkerConnectionString(dbPath), ReadWriteConnectionString(dbPath) })
            {
                using var connection = new SqliteConnection(connectionString);
                SqliteConnection.ClearPool(connection);
            }
        }
    }
}
