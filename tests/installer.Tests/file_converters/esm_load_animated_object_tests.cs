using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    public sealed class EsmLoadAnimatedObjectTests : IDisposable
    {
        static readonly (string Name, string Type)[] ExpectedColumns =
            [("form_key", "TEXT"), ("editor_id", "TEXT"), ("model_path", "TEXT"), ("unload_event", "TEXT")];
        sealed record AnimatedRow(string FormKey, string? EditorId, string? ModelPath, string? UnloadEvent);

        readonly TempDirectory _directory = new();
        readonly string _dbPath;

        public EsmLoadAnimatedObjectTests() => _dbPath = Path.Combine(_directory.Path, "data.db");

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(_dbPath);
            _directory.Dispose();
        }

        SqliteConnection Open()
        {
            var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = _dbPath, Pooling = false }.ToString());
            connection.Open();
            return connection;
        }

        static (string Name, string Type)[] Columns(SqliteConnection connection) =>
            connection.Query<(string, string)>("SELECT name, type FROM pragma_table_info('animated_objects') ORDER BY cid").ToArray();

        static string? Value(IDictionary<string, object?> row, string column) =>
            row.TryGetValue(column, out var value) ? value as string : null;

        static List<AnimatedRow> AnimatedRows(SqliteConnection connection) =>
            connection.Query("SELECT * FROM animated_objects ORDER BY editor_id")
                .Select(row => (IDictionary<string, object?>)row)
                .Select(row => new AnimatedRow((string)row["form_key"]!, Value(row, "editor_id"), Value(row, "model_path"), Value(row, "unload_event")))
                .ToList();

        [Fact]
        public async Task AnioFullImportPreservesFields()
        {
            var plugin = new TinyPlugin();
            plugin.AddAnimatedObject("FixtureA", @"Fixture\Object.NIF", null);
            plugin.AddAnimatedObject("FixtureB", null, "FixtureUnload");
            string path = plugin.Write(_directory.Path);
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(path, ct: TestContext.Current.CancellationToken);

            using var connection = Open();
            Assert.Equal(new[]
            {
                new AnimatedRow(plugin["FixtureA"], "FixtureA", @"Fixture\Object.NIF", null),
                new AnimatedRow(plugin["FixtureB"], "FixtureB", null, "FixtureUnload")
            }, AnimatedRows(connection));
        }

        [Fact]
        public async Task AnioSelectedReloadMigratesAndNormalizes()
        {
            using (var connection = Open())
            {
                connection.Execute("CREATE TABLE animated_objects (form_key TEXT PRIMARY KEY, editor_id TEXT)");
                connection.Execute("INSERT INTO animated_objects VALUES ('stale', 'stale')");
                connection.Execute("CREATE TABLE addon_nodes (form_key TEXT PRIMARY KEY, editor_id TEXT, model_path TEXT)");
                connection.Execute("INSERT INTO addon_nodes VALUES ('keep', 'keep', 'Unchanged.NIF')");
            }
            var plugin = new TinyPlugin();
            plugin.AddAnimatedObject("FixtureA", @"Fixture\Object.NIF", "FixtureUnload");
            plugin.AddAnimatedObject("FixtureB", null, null);
            string path = plugin.Write(_directory.Path);
            var plan = TableReloadPlan.Create(["animated_objects"]);
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(path, plan, TestContext.Current.CancellationToken);
            ModelPathNormalizer.Run(_dbPath, plan.Tables);

            using var verify = Open();
            Assert.Equal(new[]
            {
                new AnimatedRow(plugin["FixtureA"], "FixtureA", @"fixture\object.nif", "FixtureUnload"),
                new AnimatedRow(plugin["FixtureB"], "FixtureB", null, null)
            }, AnimatedRows(verify));
            Assert.Equal(("keep", "Unchanged.NIF"), verify.QuerySingle<(string, string)>("SELECT editor_id, model_path FROM addon_nodes WHERE form_key = 'keep'"));
        }

        [Fact]
        public async Task AnioSchemaDeclaresColumns()
        {
            using var connection = Open();
            string path = InstallerPaths.Require("src/installer/file_converters/esm_schema.sql");
            await connection.ExecuteAsync(await File.ReadAllTextAsync(path, TestContext.Current.CancellationToken));
            Assert.Equal(ExpectedColumns, Columns(connection));
        }

        [Fact]
        public async Task AnioLegacyTableGainsColumns()
        {
            using (var connection = Open())
                connection.Execute("CREATE TABLE animated_objects (form_key TEXT PRIMARY KEY, editor_id TEXT)");
            using var manager = new DatabaseManager(_dbPath);
            await manager.InitializeAsync(bulkLoad: false);
            Assert.Equal(ExpectedColumns, Columns(manager.Connection));
        }
    }
}
