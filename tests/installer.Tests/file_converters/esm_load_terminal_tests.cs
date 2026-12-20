using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Strings;
using Noggog;
using Xunit;

namespace InstallerTests
{
    // The terminal tables, loaded from a plugin built in memory through the real loader.
    public sealed class EsmLoadTerminalTests : IDisposable
    {
        const string ModelPath = @"Furniture\Terminals\FixtureDesk.nif";
        const string MarkerModelPath = @"Furniture\Markers\FixtureMarker.nif";

        readonly TinyPluginDatabase _database = new();

        public void Dispose() => _database.Dispose();

        static TranslatedString Text(string text) => new(Language.English, text);

        sealed record TerminalRow(string? Name, string? HeaderText, string? WelcomeText, string? ModelPath, string? MarkerModel);

        sealed record MarkerRow(long Ord, double OffsetX, double OffsetY, double OffsetZ, double RotationZ, string? Keyword, long EntryTypes);

        IReadOnlyList<T> Rows<T>(string table, string terminalKey, string columns) =>
            _database.Query<T>($"SELECT {columns} FROM {table} WHERE terminal = @key ORDER BY ord", new { key = terminalKey });

        [Fact]
        public async Task Terminal_StoresItsTextsAndModelPaths()
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Console", terminal =>
            {
                terminal.Name = Text("Fixture Console");
                terminal.HeaderText = Text("FIXTURE HEADER");
                terminal.WelcomeText = Text("Welcome, fixture.");
                terminal.Model = new Model { File = ModelPath };
                terminal.MarkerModel = MarkerModelPath;
            });
            await _database.LoadAsync(plugin);

            var row = _database.Query<TerminalRow>(
                "SELECT name, header_text, welcome_text, model_path, marker_model FROM terminals WHERE form_key = @key", new { key = plugin["Console"] }).Single();

            Assert.Equal(new TerminalRow("Fixture Console", "FIXTURE HEADER", "Welcome, fixture.", ModelPath, MarkerModelPath.ToLowerInvariant()), row);
        }

        [Fact]
        public async Task TerminalWithoutOptionalData_StoresNullTextsAndNoChildRows()
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Bare", terminal => terminal.WelcomeText = Text("   "));
            await _database.LoadAsync(plugin);

            var row = _database.Query<TerminalRow>(
                "SELECT name, header_text, welcome_text, model_path, marker_model FROM terminals WHERE form_key = @key", new { key = plugin["Bare"] }).Single();
            var childRows = _database.Query<long>("SELECT COUNT(*) FROM terminal_markers").Single();

            Assert.Equal(new TerminalRow(null, null, null, null, null), row);
            Assert.Equal(0, childRows);
        }

        [Fact]
        public async Task Markers_StoreOffsetRotationKeywordAndEntryTypesInRecordOrder()
        {
            var plugin = new TinyPlugin();
            var keyword = plugin.AddKeyword("DeskKeyword");
            plugin.AddTerminal("Desk", terminal =>
            {
                terminal.MarkerParameters =
                [
                    new FurnitureMarkerParameters
                    {
                        Offset = new P3Float(0f, -61f, 2.5f),
                        RotationZ = 90f,
                        Keyword = { FormKey = keyword.FormKey },
                        EntryTypes = (Furniture.EntryParameterType)5,
                    },
                    new FurnitureMarkerParameters { Offset = new P3Float(1f, 2f, 3f) },
                ];
            });
            await _database.LoadAsync(plugin);

            var rows = Rows<MarkerRow>("terminal_markers", plugin["Desk"], "ord, offset_x, offset_y, offset_z, rotation_z, keyword, entry_types");

            Assert.Equal(
                [new MarkerRow(0, 0, -61, 2.5, 90, plugin["DeskKeyword"], 5), new MarkerRow(1, 1, 2, 3, 0, null, 0)],
                rows);
        }
    }
}
