using AssetConverter;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    // The terminal tables as the schema file alone creates them. The engine's own tests and the converter tests apply esm_schema.sql
    // without DatabaseManager, so no column migration runs there and the CREATE TABLE statements must hold every column themselves.
    // The structure tests pin what a reader of the tables depends on: the columns, their types, which of them may be NULL, the defaults
    // and the key (its column order decides which lookups the key index serves).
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

        static string[] ConditionColumns(string ownerOrdColumn) =>
        [
            "terminal TEXT NOT NULL PRIMARY KEY(1)",
            $"{ownerOrdColumn} INTEGER NOT NULL PRIMARY KEY(2)",
            "ord INTEGER NOT NULL PRIMARY KEY(3)",
            "function INTEGER NOT NULL",
            "compare_op INTEGER NOT NULL",
            "or_flag INTEGER NOT NULL",
            "flags INTEGER NOT NULL DEFAULT 0",
            "compare_value REAL",
            "compare_global TEXT",
            "run_on INTEGER NOT NULL",
            "reference TEXT",
            "param1_num INTEGER",
            "param1_record TEXT",
            "param1_string TEXT",
            "param2_num INTEGER",
            "param2_record TEXT",
            "param2_string TEXT",
            "param3 INTEGER",
        ];

        static readonly Dictionary<string, string[]> ExpectedColumns = new()
        {
            ["terminals"] =
            [
                "form_key TEXT PRIMARY KEY(1)",
                "editor_id TEXT",
                "name TEXT",
                "header_text TEXT",
                "welcome_text TEXT",
                "model_path TEXT",
                "marker_model TEXT",
            ],
            ["terminal_markers"] =
            [
                "terminal TEXT NOT NULL PRIMARY KEY(1)",
                "ord INTEGER NOT NULL PRIMARY KEY(2)",
                "offset_x REAL NOT NULL",
                "offset_y REAL NOT NULL",
                "offset_z REAL NOT NULL",
                "rotation_z REAL NOT NULL",
                "keyword TEXT",
                "entry_types INTEGER NOT NULL",
            ],
            ["terminal_menu_items"] =
            [
                "terminal TEXT NOT NULL PRIMARY KEY(1)",
                "ord INTEGER NOT NULL PRIMARY KEY(2)",
                "item_id INTEGER NOT NULL",
                "item_type INTEGER NOT NULL",
                "item_text TEXT",
                "response_text TEXT",
                "display_text TEXT",
                "image TEXT",
                "submenu TEXT",
            ],
            ["terminal_body_texts"] =
            [
                "terminal TEXT NOT NULL PRIMARY KEY(1)",
                "ord INTEGER NOT NULL PRIMARY KEY(2)",
                "text TEXT",
            ],
            ["terminal_holotapes"] =
            [
                "terminal TEXT NOT NULL PRIMARY KEY(1)",
                "ord INTEGER NOT NULL PRIMARY KEY(2)",
                "holotape TEXT NOT NULL",
                "count INTEGER NOT NULL",
            ],
            ["terminal_menu_item_conditions"] = ConditionColumns("item_ord"),
            ["terminal_body_text_conditions"] = ConditionColumns("body_ord"),
        };

        public static TheoryData<string> TerminalTables() => new(ExpectedColumns.Keys);

        [Theory]
        [MemberData(nameof(TerminalTables))]
        public void TheTable_HoldsExactlyTheColumnsTypesConstraintsAndKeyItsReadersDependOn(string table)
        {
            var columns = _connection.Query<string>($@"
                SELECT name || ' ' || type
                    || CASE WHEN ""notnull"" = 1 THEN ' NOT NULL' ELSE '' END
                    || CASE WHEN dflt_value IS NOT NULL THEN ' DEFAULT ' || dflt_value ELSE '' END
                    || CASE WHEN pk > 0 THEN ' PRIMARY KEY(' || pk || ')' ELSE '' END
                FROM pragma_table_info('{table}') ORDER BY cid").ToList();

            Assert.Equal(ExpectedColumns[table], columns);
        }

        [Fact]
        public void OnlyTheTerminalRowIsLinkedToTheRecordsTable()
        {
            var links = _connection.Query<string>(
                string.Join(" UNION ALL ", ExpectedColumns.Keys.Select(table =>
                    $@"SELECT '{table}.' || ""from"" || ' -> ' || ""table"" || '.' || ""to"" FROM pragma_foreign_key_list('{table}')"))).ToList();

            Assert.Equal(["terminals.form_key -> records.form_key"], links);
        }

        [Fact]
        public void TheSameHolotapeTwiceInOneTerminal_StoresBothEntries()
        {
            _connection.Execute(@"INSERT INTO terminal_holotapes (terminal, ord, holotape, count) VALUES
                ('terminal', 0, 'tape', 1), ('terminal', 1, 'tape', 2)");

            Assert.Equal([1, 2], _connection.Query<int>("SELECT count FROM terminal_holotapes WHERE terminal = 'terminal' ORDER BY ord"));
        }
    }
}
