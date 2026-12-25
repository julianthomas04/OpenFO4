using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    /// <summary>A temp database that a <see cref="TinyPlugin"/> is loaded into through the real loader, for tests that read the stored rows back.</summary>
    internal sealed class TinyPluginDatabase : IDisposable
    {
        readonly TempDirectory _directory = new();

        static TinyPluginDatabase() => DefaultTypeMap.MatchNamesWithUnderscores = true;

        string DatabasePath => Path.Combine(_directory.Path, "data.db");

        public async Task LoadAsync(TinyPlugin plugin)
        {
            string esmPath = plugin.Write(_directory.Path);
            await new ESMLoader(DatabasePath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(esmPath, ct: TestContext.Current.CancellationToken);
        }

        public Task ReloadAsync(TinyPlugin plugin, params string[] tables)
        {
            string esmPath = plugin.Write(_directory.Path);
            return new ESMLoader(DatabasePath) { Memory = MemoryBudget.Unlimited() }
                .ReloadTablesAsync(esmPath, TableReloadPlan.Create(tables), TestContext.Current.CancellationToken);
        }

        public IReadOnlyList<T> Query<T>(string sql, object? parameters = null)
        {
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder
            {
                DataSource = DatabasePath,
                Mode = SqliteOpenMode.ReadOnly,
                Pooling = false,
            }.ToString());
            connection.Open();
            return connection.Query<T>(sql, parameters).ToList();
        }

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(DatabasePath);
            _directory.Dispose();
        }
    }
}
