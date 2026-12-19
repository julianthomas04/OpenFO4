using System.Data;
using AssetConverter;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    public sealed class EsmDatabaseConnectionsTests : IDisposable
    {
        readonly TempDirectory _directory = new();

        string PathOf(string name) => Path.Combine(_directory.Path, name);

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(PathOf("a.db"));
            EsmDatabaseConnections.ReleasePooled(PathOf("b.db"));
            _directory.Dispose();
        }

        static void OpenAndClose(string connectionString)
        {
            using var connection = new SqliteConnection(connectionString);
            connection.Open();
        }

        static long CacheSizeOfThePooledConnection(string connectionString)
        {
            using var connection = new SqliteConnection(connectionString);
            connection.Open();
            using var command = connection.CreateCommand();
            command.CommandText = "PRAGMA cache_size";
            return (long)command.ExecuteScalar()!;
        }

        static void SetCacheSizeAndReturnToThePool(string connectionString, long pages)
        {
            using var connection = new SqliteConnection(connectionString);
            connection.Open();
            using var command = connection.CreateCommand();
            command.CommandText = $"PRAGMA cache_size = {pages}";
            command.ExecuteNonQuery();
        }

        public static TheoryData<string> PooledKinds => ["manager", "read-write"];

        static string ConnectionStringOf(string kind, string path) => kind switch
        {
            "manager" => EsmDatabaseConnections.ManagerConnectionString(path),
            _ => EsmDatabaseConnections.ReadWriteConnectionString(path),
        };

        [Fact]
        public void WorkerConnection_AfterItWasClosed_LetsTheDatabaseFileBeDeletedWithoutAnyRelease()
        {
            string path = PathOf("a.db");
            OpenAndClose(EsmDatabaseConnections.ManagerConnectionString(path));
            EsmDatabaseConnections.ReleasePooled(path);
            using (var worker = DatabaseManager.OpenWorkerConnection(path))
                Assert.Equal(ConnectionState.Open, worker.State);

            File.Delete(path);

            Assert.False(File.Exists(path));
        }

        [Theory]
        [MemberData(nameof(PooledKinds))]
        public void ReleasePooled_AfterTheConnectionWasClosed_LetsTheDatabaseFileBeDeleted(string kind)
        {
            string path = PathOf("a.db");
            OpenAndClose(EsmDatabaseConnections.ManagerConnectionString(path));
            OpenAndClose(ConnectionStringOf(kind, path));

            EsmDatabaseConnections.ReleasePooled(path);

            File.Delete(path);
            Assert.False(File.Exists(path));
        }

        [Theory]
        [MemberData(nameof(PooledKinds))]
        public void ReleasePooled_OfAnotherDatabase_KeepsThePooledConnectionOfThisOne(string kind)
        {
            const long marker = -1234;
            string mine = PathOf("a.db");
            OpenAndClose(EsmDatabaseConnections.ManagerConnectionString(mine));
            OpenAndClose(EsmDatabaseConnections.ManagerConnectionString(PathOf("b.db")));
            SetCacheSizeAndReturnToThePool(ConnectionStringOf(kind, mine), marker);

            EsmDatabaseConnections.ReleasePooled(PathOf("b.db"));

            Assert.Equal(marker, CacheSizeOfThePooledConnection(ConnectionStringOf(kind, mine)));
        }

        [Theory]
        [MemberData(nameof(PooledKinds))]
        public void ReleasePooled_OfThisDatabase_DropsItsPooledConnection(string kind)
        {
            const long marker = -1234;
            string path = PathOf("a.db");
            OpenAndClose(EsmDatabaseConnections.ManagerConnectionString(path));
            SetCacheSizeAndReturnToThePool(ConnectionStringOf(kind, path), marker);

            EsmDatabaseConnections.ReleasePooled(path);

            Assert.NotEqual(marker, CacheSizeOfThePooledConnection(ConnectionStringOf(kind, path)));
        }
    }
}
