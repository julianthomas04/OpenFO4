using AssetConverter;
using InstallerTests.Support;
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

        static TerminalMenuItem Item(int itemId, int type, string text, Action<TerminalMenuItem>? configure = null)
        {
            var item = new TerminalMenuItem { ItemId = (ushort)itemId, Type = (TerminalMenuItem.Types)type, ItemText = Text(text) };
            configure?.Invoke(item);
            return item;
        }

        sealed record TerminalRow(string? Name, string? HeaderText, string? WelcomeText, string? ModelPath, string? MarkerModel);

        sealed record MarkerRow(long Ord, double OffsetX, double OffsetY, double OffsetZ, double RotationZ, string? Keyword, long EntryTypes);

        sealed record MenuItemRow(long Ord, long ItemId, long ItemType, string? ItemText, string? ResponseText, string? DisplayText, string? Image, string? Submenu);

        sealed record BodyTextRow(long Ord, string? Text);

        sealed record HolotapeRow(long Ord, string Holotape, long Count);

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
            plugin.AddTerminal("Bare", _ => { });
            await _database.LoadAsync(plugin);

            var row = _database.Query<TerminalRow>(
                "SELECT name, header_text, welcome_text, model_path, marker_model FROM terminals WHERE form_key = @key", new { key = plugin["Bare"] }).Single();
            var childRows = _database.Query<long>(
                @"SELECT (SELECT COUNT(*) FROM terminal_markers) + (SELECT COUNT(*) FROM terminal_menu_items)
                       + (SELECT COUNT(*) FROM terminal_body_texts) + (SELECT COUNT(*) FROM terminal_holotapes)").Single();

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
                        Offset = new P3Float(0f, -7.25f, 2.5f),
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
                [new MarkerRow(0, 0, -7.25, 2.5, 90, plugin["DeskKeyword"], 5), new MarkerRow(1, 1, 2, 3, 0, null, 0)],
                rows);
        }

        public static TheoryData<string, FurnitureMarkerParameters> NonFiniteMarkers() => new()
        {
            { "offset X", new FurnitureMarkerParameters { Offset = new P3Float(float.NaN, 0f, 0f) } },
            { "offset Y", new FurnitureMarkerParameters { Offset = new P3Float(0f, float.PositiveInfinity, 0f) } },
            { "offset Z", new FurnitureMarkerParameters { Offset = new P3Float(0f, 0f, float.NegativeInfinity) } },
            { "rotation Z", new FurnitureMarkerParameters { RotationZ = float.NaN } },
        };

        [Theory]
        [MemberData(nameof(NonFiniteMarkers))]
        public async Task Marker_WithANonFiniteValue_FailsNamingTheRecordMarkerAndField(string field, FurnitureMarkerParameters marker)
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Desk", terminal => terminal.MarkerParameters = [new FurnitureMarkerParameters(), marker]);

            var failure = await Assert.ThrowsAsync<UnsupportedEsmDataException>(() => _database.LoadAsync(plugin));

            Assert.Contains($"TERM {plugin["Desk"]} (Desk) marker 1: the {field} is ", failure.Message);
        }

        [Fact]
        public async Task MenuItems_StoreEveryFieldInRecordOrder()
        {
            var plugin = new TinyPlugin();
            var submenu = plugin.AddTerminal("Submenu", _ => { });
            plugin.AddTerminal("Root", terminal =>
            {
                terminal.MenuItems =
                [
                    Item(7, 8, "Read log", item =>
                    {
                        item.ResponseText = Text("Reading...");
                        item.DisplayText = Text("The log text.");
                    }),
                    Item(2, 4, "Open submenu", item => item.Submenu.FormKey = submenu.FormKey),
                    Item(3, 16, "Show picture", item => item.ImageFile = @"Interface\Fixture\Picture.dds"),
                    Item(4, 5, "Back"),
                ];
            });
            await _database.LoadAsync(plugin);

            var rows = Rows<MenuItemRow>("terminal_menu_items", plugin["Root"], "ord, item_id, item_type, item_text, response_text, display_text, image, submenu");

            Assert.Equal(
                [
                    new MenuItemRow(0, 7, 8, "Read log", "Reading...", "The log text.", null, null),
                    new MenuItemRow(1, 2, 4, "Open submenu", null, null, null, plugin["Submenu"]),
                    new MenuItemRow(2, 3, 16, "Show picture", null, null, @"Interface\Fixture\Picture.dds", null),
                    new MenuItemRow(3, 4, 5, "Back", null, null, null, null),
                ],
                rows);
        }

        [Fact]
        public async Task BodyTexts_StoreEachTextInRecordOrder()
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Notes", terminal =>
            {
                terminal.BodyTexts = [new TerminalBodyText { Text = Text("First body.") }, new TerminalBodyText { Text = Text("Second body.") }];
            });
            await _database.LoadAsync(plugin);

            var rows = Rows<BodyTextRow>("terminal_body_texts", plugin["Notes"], "ord, text");

            Assert.Equal([new BodyTextRow(0, "First body."), new BodyTextRow(1, "Second body.")], rows);
        }

        [Fact]
        public async Task Holotapes_StoreEachTapeWithItsCount()
        {
            var plugin = new TinyPlugin();
            var tapeA = FormKey.Factory($"0ABC01:{TinyPlugin.PluginFileName}");
            var tapeB = FormKey.Factory($"0ABC02:{TinyPlugin.PluginFileName}");
            plugin.AddTerminal("Archive", terminal =>
            {
                terminal.Holotapes = [new TerminalHolotapeEntry { Holotape = { FormKey = tapeA }, Count = 1 }, new TerminalHolotapeEntry { Holotape = { FormKey = tapeB }, Count = 3 }];
            });
            await _database.LoadAsync(plugin);

            var rows = Rows<HolotapeRow>("terminal_holotapes", plugin["Archive"], "ord, holotape, count");

            Assert.Equal([new HolotapeRow(0, tapeA.ToString(), 1), new HolotapeRow(1, tapeB.ToString(), 3)], rows);
        }

        [Fact]
        public async Task HolotapeWithANullLink_IsSkippedWithOneWarningAndTheRestLoads()
        {
            var plugin = new TinyPlugin();
            var tape = FormKey.Factory($"0ABC01:{TinyPlugin.PluginFileName}");
            plugin.AddTerminal("Archive", terminal =>
            {
                terminal.Holotapes = [new TerminalHolotapeEntry { Count = 2 }, new TerminalHolotapeEntry { Holotape = { FormKey = tape }, Count = 1 }];
            });
            var warnings = new StringWriter();
            using (FlowConsole.RedirectOut(warnings))
                await _database.LoadAsync(plugin);

            var rows = Rows<HolotapeRow>("terminal_holotapes", plugin["Archive"], "ord, holotape, count");

            Assert.Equal([new HolotapeRow(1, tape.ToString(), 1)], rows);
            var warning = Assert.Single(warnings.ToString().Split(Environment.NewLine, StringSplitOptions.RemoveEmptyEntries), line => line.Contains("terminal_holotapes"));
            Assert.Equal($"  WARNING: terminal_holotapes {plugin["Archive"]}#0: row skipped, the holotape link is null", warning);
        }

        [Fact]
        public async Task LoadingAChangedPluginOverTheSameDatabase_ReplacesTheTerminalAndItsHolotapes()
        {
            var tape = FormKey.Factory($"0ABC01:{TinyPlugin.PluginFileName}");
            TinyPlugin PluginWith(string name, int holotapeCount)
            {
                var plugin = new TinyPlugin();
                plugin.AddTerminal("Archive", terminal =>
                {
                    terminal.Name = Text(name);
                    terminal.Holotapes = [new TerminalHolotapeEntry { Holotape = { FormKey = tape }, Count = holotapeCount }];
                });
                return plugin;
            }
            await _database.LoadAsync(PluginWith("First", 1));
            var changed = PluginWith("Second", 3);

            await _database.LoadAsync(changed);

            Assert.Equal("Second", _database.Query<string>("SELECT name FROM terminals WHERE form_key = @key", new { key = changed["Archive"] }).Single());
            Assert.Equal([new HolotapeRow(0, tape.ToString(), 3)], Rows<HolotapeRow>("terminal_holotapes", changed["Archive"], "ord, holotape, count"));
        }

        [Fact]
        public void ReloadingAnyTerminalTable_ReloadsAllOfThem()
        {
            var plan = TableReloadPlan.Create(["terminal_holotapes"]);

            Assert.Equal(["terminal_body_texts", "terminal_holotapes", "terminal_markers", "terminal_menu_items", "terminals"], plan.Tables);
            Assert.Equal(["TERM"], plan.RecordTypes);
        }
    }
}
