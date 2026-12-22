using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    public sealed class TinyPluginDatabaseTests : IDisposable
    {
        readonly TinyPluginDatabase _database = new();

        public void Dispose() => _database.Dispose();

        [Fact]
        public async Task Query_OpensTheDatabaseReadOnly_SoATestCannotChangeTheStoredRows()
        {
            await _database.LoadAsync(new TinyPlugin());

            Assert.Throws<SqliteException>(() => _database.Query<long>("CREATE TABLE written_by_a_test (id INTEGER)"));
        }
    }
}