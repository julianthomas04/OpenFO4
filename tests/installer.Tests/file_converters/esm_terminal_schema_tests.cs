using AssetConverter;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    // The terminal tables as the schema file alone creates them. The engine's own tests and the converter tests apply esm_schema.sql
    // without DatabaseManager, so no column migration runs there and the CREATE TABLE statements must hold every column themselves.
    public sealed class EsmTerminalSchemaTests : IAsyncLifetime
    {
        readonly SqliteConnection _connection = new("Data Source=:memory:");

        public async ValueTask InitializeAsync()
        {
            await _connection.OpenAsync(TestContext.Current.CancellationToken);
            await _connection.ExecuteAsync(await File.ReadAllTextAsync(InstallerPaths.Require("src/installer/file_converters/esm_schema.sql"), TestContext.Current.CancellationToken));
        }

        public ValueTask DisposeAsync()
        {
            _connection.Dispose();
            return ValueTask.CompletedTask;
        }

        [Fact]
        public void TheSchemaAlone_GivesTerminalsEveryTextAndModelColumn()
        {
            var columns = _connection.Query<string>("SELECT name FROM pragma_table_info('terminals')").ToList();

            Assert.Equal(new[] { "form_key", "editor_id", "name", "header_text", "welcome_text", "model_path", "marker_model" }, columns);
        }

        [Theory]
        [InlineData("terminal_markers", "entry_types")]
        [InlineData("terminal_holotapes", "holotape")]
        public void TheValueTheLoaderAlwaysWrites_IsNotNullInTheSchema(string table, string column)
        {
            var notNull = _connection.QuerySingle<long>($"SELECT \"notnull\" FROM pragma_table_info('{table}') WHERE name = @column", new { column });

            Assert.Equal(1, notNull);
        }
    }
}