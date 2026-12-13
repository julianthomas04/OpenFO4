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

        /// <summary>
        /// The private-cache connection of a parallel worker group, which avoids SQLITE_LOCKED under shared-cache and WAL.
        /// It is not pooled: a group holds it for its whole load, so a pool saves nothing, and Microsoft.Data.Sqlite's pool can
        /// hand one connection to two threads that open connections to the same database at once.
        /// </summary>
        public static string WorkerConnectionString(string dbPath) => new SqliteConnectionStringBuilder
        {
            DataSource = dbPath,
            Mode = SqliteOpenMode.ReadWrite,
            Cache = SqliteCacheMode.Default,
            Pooling = false
        }.ToString();

        /// <summary>The connection of the single-pass write steps that run after the load on an existing database.</summary>
        public static string ReadWriteConnectionString(string dbPath) => new SqliteConnectionStringBuilder
        {
            DataSource = dbPath,
            Mode = SqliteOpenMode.ReadWrite
        }.ToString();

        /// <summary>
        /// Closes the pooled connections that keep <paramref name="dbPath"/> open (the manager's and the read-write steps'), so
        /// the file can be deleted. Only this database's pools are cleared: <see cref="SqliteConnection.ClearAllPools"/> also
        /// disposes connections that another database is just being handed out, which fails that database's owner with an
        /// <see cref="ObjectDisposedException"/>. The same holds within one database: clearing its pools while anything else is
        /// opening it disposes the handle that open is being given, so call this only when nothing else is opening that database.
        /// </summary>
        public static void ReleasePooled(string dbPath)
        {
            foreach (var connectionString in new[] { ManagerConnectionString(dbPath), ReadWriteConnectionString(dbPath) })
            {
                using var connection = new SqliteConnection(connectionString);
                SqliteConnection.ClearPool(connection);
            }
        }
    }
}
