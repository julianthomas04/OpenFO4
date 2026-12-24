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

        sealed record ConditionRow(long Ord, long Function, long CompareOp, long OrFlag, double? CompareValue, string? Param1Record, long? Param2Num);

        const string ConditionColumns = "ord, function, compare_op, or_flag, compare_value, param1_record, param2_num";

        static ConditionFloat Literal(Condition.Function function, CompareOperator op, float value, Condition.Flag flags = 0) =>
            new() { Data = new FunctionConditionData { Function = function }, CompareOperator = op, ComparisonValue = value, Flags = flags };

        static ConditionFloat StageDone(FormKey quest, int stage, float value) => new()
        {
            Data = new FunctionConditionData { Function = Condition.Function.GetStageDone, ParameterOneRecord = new FormLink<IFallout4MajorRecordGetter>(quest), ParameterTwoNumber = stage },
            CompareOperator = CompareOperator.EqualTo,
            ComparisonValue = value,
        };

        IReadOnlyList<ConditionRow> Conditions(string table, string ownerColumn, string terminalKey, int ownerOrd) =>
            _database.Query<ConditionRow>($"SELECT {ConditionColumns} FROM {table} WHERE terminal = @key AND {ownerColumn} = @ownerOrd ORDER BY ord", new { key = terminalKey, ownerOrd });

        IReadOnlyList<T> Rows<T>(string table, string terminalKey, string columns) =>
            _database.Query<T>($"SELECT {columns} FROM {table} WHERE terminal = @key ORDER BY ord", new { key = terminalKey });

        async Task<TerminalRow> LoadedTerminalRow(Action<Terminal> configure)
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Blank", configure);
            await _database.LoadAsync(plugin);

            return _database.Query<TerminalRow>(
                "SELECT name, header_text, welcome_text, model_path, marker_model FROM terminals WHERE form_key = @key", new { key = plugin["Blank"] }).Single();
        }

        async Task<MenuItemRow> LoadedMenuItemRow(TerminalMenuItem item)
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Blank", terminal => terminal.MenuItems = [item]);
            await _database.LoadAsync(plugin);

            return Rows<MenuItemRow>("terminal_menu_items", plugin["Blank"], "ord, item_id, item_type, item_text, response_text, display_text, image, submenu").Single();
        }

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
                       + (SELECT COUNT(*) FROM terminal_body_texts) + (SELECT COUNT(*) FROM terminal_holotapes)
                       + (SELECT COUNT(*) FROM terminal_menu_item_conditions) + (SELECT COUNT(*) FROM terminal_body_text_conditions)").Single();

            Assert.Equal(new TerminalRow(null, null, null, null, null), row);
            Assert.Equal(0, childRows);
        }

        [Fact]
        public async Task TerminalName_OfOnlyWhitespace_IsStoredAsRead()
        {
            var row = await LoadedTerminalRow(terminal => terminal.Name = Text("   "));

            Assert.Equal("   ", row.Name);
        }

        [Fact]
        public async Task TerminalHeaderText_OfOnlyWhitespace_IsStoredAsRead()
        {
            var row = await LoadedTerminalRow(terminal => terminal.HeaderText = Text("   "));

            Assert.Equal("   ", row.HeaderText);
        }

        [Fact]
        public async Task TerminalWelcomeText_OfOnlyWhitespace_IsStoredAsRead()
        {
            var row = await LoadedTerminalRow(terminal => terminal.WelcomeText = Text("   "));

            Assert.Equal("   ", row.WelcomeText);
        }

        [Fact]
        public async Task MenuItemText_OfOnlyWhitespace_IsStoredAsRead()
        {
            var row = await LoadedMenuItemRow(Item(1, 8, "   "));

            Assert.Equal("   ", row.ItemText);
        }

        [Fact]
        public async Task MenuItemResponseText_OfOnlyWhitespace_IsStoredAsRead()
        {
            var row = await LoadedMenuItemRow(Item(1, 8, "Fixture item", item => item.ResponseText = Text("   ")));

            Assert.Equal("   ", row.ResponseText);
        }

        [Fact]
        public async Task MenuItemDisplayText_OfOnlyWhitespace_IsStoredAsRead()
        {
            var row = await LoadedMenuItemRow(Item(1, 8, "Fixture item", item => item.DisplayText = Text("   ")));

            Assert.Equal("   ", row.DisplayText);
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
                    Item(4, 5, "Doxo"),
                ];
            });
            await _database.LoadAsync(plugin);

            var rows = Rows<MenuItemRow>("terminal_menu_items", plugin["Root"], "ord, item_id, item_type, item_text, response_text, display_text, image, submenu");

            Assert.Equal(
                [
                    new MenuItemRow(0, 7, 8, "Read log", "Reading...", "The log text.", null, null),
                    new MenuItemRow(1, 2, 4, "Open submenu", null, null, null, plugin["Submenu"]),
                    new MenuItemRow(2, 3, 16, "Show picture", null, null, @"Interface\Fixture\Picture.dds", null),
                    new MenuItemRow(3, 4, 5, "Doxo", null, null, null, null),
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
        public async Task MenuItemConditions_StoreEachItemsListInRecordOrderWithItsFields()
        {
            var plugin = new TinyPlugin();
            var quest = FormKey.Factory($"0ABC10:{TinyPlugin.PluginFileName}");
            plugin.AddTerminal("Root", terminal =>
            {
                var first = Item(1, 8, "Rukal");
                first.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.GreaterThanOrEqualTo, 6.5f, Condition.Flag.OR));
                first.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.LessThan, 18f));
                first.Conditions.Add(StageDone(quest, 10, 1f));
                var third = Item(3, 8, "Xufap");
                third.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.NotEqualTo, 2f));
                terminal.MenuItems = [first, Item(2, 8, "Second"), third];
            });
            await _database.LoadAsync(plugin);

            Assert.Equal(
                [
                    new ConditionRow(0, (long)Condition.Function.GetCurrentTime, (long)CompareOperator.GreaterThanOrEqualTo, 1, 6.5, null, 0),
                    new ConditionRow(1, (long)Condition.Function.GetCurrentTime, (long)CompareOperator.LessThan, 0, 18, null, 0),
                    new ConditionRow(2, (long)Condition.Function.GetStageDone, (long)CompareOperator.EqualTo, 0, 1, quest.ToString(), 10),
                ],
                Conditions("terminal_menu_item_conditions", "item_ord", plugin["Root"], 0));
            Assert.Empty(Conditions("terminal_menu_item_conditions", "item_ord", plugin["Root"], 1));
            Assert.Equal(
                [new ConditionRow(0, (long)Condition.Function.GetCurrentTime, (long)CompareOperator.NotEqualTo, 0, 2, null, 0)],
                Conditions("terminal_menu_item_conditions", "item_ord", plugin["Root"], 2));
        }

        [Fact]
        public async Task BodyTextConditions_StoreEachBodyTextsListInRecordOrder()
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Notes", terminal =>
            {
                var second = new TerminalBodyText { Text = Text("Second body.") };
                second.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.EqualTo, 4f, Condition.Flag.OR));
                second.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.EqualTo, 5f));
                terminal.BodyTexts = [new TerminalBodyText { Text = Text("First body.") }, second];
            });
            await _database.LoadAsync(plugin);

            Assert.Empty(Conditions("terminal_body_text_conditions", "body_ord", plugin["Notes"], 0));
            Assert.Equal(
                [
                    new ConditionRow(0, (long)Condition.Function.GetCurrentTime, (long)CompareOperator.EqualTo, 1, 4, null, 0),
                    new ConditionRow(1, (long)Condition.Function.GetCurrentTime, (long)CompareOperator.EqualTo, 0, 5, null, 0),
                ],
                Conditions("terminal_body_text_conditions", "body_ord", plugin["Notes"], 1));
        }

        [Fact]
        public async Task ConditionsOfTwoTerminals_DoNotMixEvenWithTheSameItemOrds()
        {
            var plugin = new TinyPlugin();
            foreach (var (name, hour) in new[] { ("Alpha", 1f), ("Beta", 2f) })
            {
                plugin.AddTerminal(name, terminal =>
                {
                    var item = Item(1, 8, name);
                    item.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.EqualTo, hour));
                    terminal.MenuItems = [item];
                });
            }
            await _database.LoadAsync(plugin);

            Assert.Equal(1.0, Assert.Single(Conditions("terminal_menu_item_conditions", "item_ord", plugin["Alpha"], 0)).CompareValue);
            Assert.Equal(2.0, Assert.Single(Conditions("terminal_menu_item_conditions", "item_ord", plugin["Beta"], 0)).CompareValue);
        }

        [Fact]
        public async Task ReloadingTheTerminalTables_ReplacesTheConditionsAndLeavesNoStaleRows()
        {
            TinyPlugin PluginWith(int conditionCount, bool bodyCondition)
            {
                var plugin = new TinyPlugin();
                plugin.AddTerminal("Root", terminal =>
                {
                    var item = Item(1, 8, "Xaga");
                    for (int index = 0; index < conditionCount; index++)
                        item.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.EqualTo, conditionCount * 10 + index));
                    var body = new TerminalBodyText { Text = Text("Body.") };
                    if (bodyCondition)
                        body.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.EqualTo, 9f));
                    terminal.MenuItems = [item];
                    terminal.BodyTexts = [body];
                });
                return plugin;
            }
            await _database.LoadAsync(PluginWith(2, bodyCondition: true));
            var changed = PluginWith(1, bodyCondition: false);

            await _database.ReloadAsync(changed, "terminal_menu_item_conditions");

            Assert.Equal([10.0], Conditions("terminal_menu_item_conditions", "item_ord", changed["Root"], 0).Select(row => row.CompareValue));
            Assert.Empty(Conditions("terminal_body_text_conditions", "body_ord", changed["Root"], 0));
        }

        [Fact]
        public async Task MenuItemCondition_TheMapperRejects_FailsNamingTheTerminalItemAndCondition()
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Root", terminal =>
            {
                var rejected = Item(2, 8, "Rejected");
                rejected.Conditions.Add(Literal(Condition.Function.GetCurrentTime, CompareOperator.EqualTo, 1f));
                rejected.Conditions.Add(new ConditionGlobal { Data = new FunctionConditionData { Function = Condition.Function.GetCurrentTime } });
                terminal.MenuItems = [Item(1, 8, "Xeti"), rejected];
            });

            var failure = await Assert.ThrowsAsync<UnsupportedEsmDataException>(() => _database.LoadAsync(plugin));

            Assert.StartsWith($"TERM {plugin["Root"]} (Root) menu item 1 condition 1: a ", failure.Message);
            Assert.EndsWith(" condition has no comparison value the database can store.", failure.Message);
        }

        [Fact]
        public async Task BodyTextCondition_TheMapperRejects_FailsNamingTheTerminalBodyTextAndCondition()
        {
            var plugin = new TinyPlugin();
            plugin.AddTerminal("Notes", terminal =>
            {
                var rejected = new TerminalBodyText { Text = Text("Rejected.") };
                rejected.Conditions.Add(new ConditionGlobal { Data = new FunctionConditionData { Function = Condition.Function.GetCurrentTime } });
                terminal.BodyTexts = [rejected];
            });

            var failure = await Assert.ThrowsAsync<UnsupportedEsmDataException>(() => _database.LoadAsync(plugin));

            Assert.StartsWith($"TERM {plugin["Notes"]} (Notes) body text 0 condition 0: a ", failure.Message);
            Assert.EndsWith(" condition has no comparison value the database can store.", failure.Message);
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
            await _database.LoadAsync(PluginWith("Rukal", 1));
            var changed = PluginWith("Second", 3);

            await _database.LoadAsync(changed);

            Assert.Equal("Second", _database.Query<string>("SELECT name FROM terminals WHERE form_key = @key", new { key = changed["Archive"] }).Single());
            Assert.Equal([new HolotapeRow(0, tape.ToString(), 3)], Rows<HolotapeRow>("terminal_holotapes", changed["Archive"], "ord, holotape, count"));
        }

        [Fact]
        public void ReloadingAnyTerminalTable_ReloadsAllOfThem()
        {
            var plan = TableReloadPlan.Create(["terminal_holotapes"]);

            Assert.Equal(["terminal_body_text_conditions", "terminal_body_texts", "terminal_holotapes", "terminal_markers", "terminal_menu_item_conditions", "terminal_menu_items", "terminals"], plan.Tables);
            Assert.Equal(["TERM"], plan.RecordTypes);
        }
    }
}
