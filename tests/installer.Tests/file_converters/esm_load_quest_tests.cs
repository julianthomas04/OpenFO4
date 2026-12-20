using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Noggog;
using Xunit;

namespace InstallerTests
{
    // The quest tables. A real binary plugin built from Mutagen's in-memory records is loaded through the real loader;
    // every name, text and value in it is made up.
    public sealed class EsmLoadQuestTests : IDisposable
    {
        const long GetStageDone = 59;

        static readonly string[] FillColumns =
        [
            "forced_ref", "unique_actor", "specific_location", "location_alias", "location_keyword", "ref_type", "near_alias", "near_type",
            "event", "event_data", "external_quest", "external_alias", "create_object", "create_alias", "create_mode", "create_level",
        ];

        readonly TempDirectory _directory = new();
        readonly string _dbPath;

        public EsmLoadQuestTests() => _dbPath = Path.Combine(_directory.Path, "data.db");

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

        async Task<SqliteConnection> LoadAsync(TinyPlugin plugin)
        {
            string esmPath = plugin.Write(_directory.Path);
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(esmPath, ct: TestContext.Current.CancellationToken);
            return Open();
        }

        static QuestData Data(byte priority = 0, Quest.TypeEnum type = Quest.TypeEnum.None, Quest.Flag flags = 0) =>
            new() { Priority = priority, Type = type, Flags = flags };

        static Quest AddQuest(TinyPlugin plugin, string editorId, Action<Quest>? configure = null) =>
            plugin.AddQuest(editorId, quest =>
            {
                quest.Data = Data();
                configure?.Invoke(quest);
            });

        static ConditionFloat StageDone(FormKey quest, int stage) => new ConditionFloat
        {
            Data = new FunctionConditionData
            {
                Function = Condition.Function.GetStageDone,
                ParameterOneRecord = new FormLink<IFallout4MajorRecordGetter>(quest),
                ParameterTwoNumber = stage,
            },
            CompareOperator = CompareOperator.EqualTo,
            ComparisonValue = 1f,
        };

        static string Flatten(Exception error) => error is AggregateException aggregate
            ? string.Join(" | ", aggregate.Flatten().InnerExceptions.Select(Flatten))
            : error.Message + (error.InnerException is null ? "" : " | " + Flatten(error.InnerException));

        /// <summary>Pins the fill type of an alias row and that exactly the given fill columns are set, with the given values.</summary>
        static void AssertFill(IDictionary<string, object?> alias, string fillType, params (string Column, object Value)[] columns)
        {
            Assert.Equal(fillType, alias["fill_type"]);
            var filled = FillColumns.Where(column => alias[column] is not null)
                .Select(column => $"{column}={(alias[column] is byte[] bytes ? Convert.ToHexString(bytes) : alias[column])}");
            Assert.Equal(columns.Select(entry => $"{entry.Column}={entry.Value}").Order(StringComparer.Ordinal), filled.Order(StringComparer.Ordinal));
        }

        static Dictionary<long, IDictionary<string, object?>> AliasesById(SqliteConnection connection, string quest) =>
            connection.Query("SELECT * FROM quest_aliases WHERE quest = @quest", new { quest })
                .Select(row => (IDictionary<string, object?>)row).ToDictionary(row => (long)row["alias_id"]!);

        async Task<Dictionary<long, IDictionary<string, object?>>> LoadAliasesAsync(Action<TinyPlugin, Quest> configure)
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "QuestWithAliases", record => configure(plugin, record));
            using var connection = await LoadAsync(plugin);
            return AliasesById(connection, quest.FormKey.ToString());
        }

        [Fact]
        public async Task Quest_StoresPriorityTypeNameRawFlagsAndEvent()
        {
            var plugin = new TinyPlugin();
            var group = plugin.AddKeyword("QuestGroupKeyword");
            plugin.AddQuest("QuestFull", quest =>
            {
                quest.Name = "Made Up Name";
                quest.QuestGroup.SetTo(group.FormKey);
                quest.Data = Data(priority: 77, Quest.TypeEnum.SideQuests, Quest.Flag.StartGameEnabled | Quest.Flag.RunOnce | Quest.Flag.HasDialogueData);
                quest.Event = new RecordType("TEST");
            });
            AddQuest(plugin, "QuestBare");

            using var connection = await LoadAsync(plugin);
            var full = connection.QuerySingle("SELECT * FROM quests WHERE form_key = @key", new { key = plugin["QuestFull"] });
            var bare = connection.QuerySingle("SELECT * FROM quests WHERE form_key = @key", new { key = plugin["QuestBare"] });

            Assert.Equal(("Made Up Name", 77L, "SideQuests", (long)(0x1 | 0x100 | 0x8000), "TEST", plugin["QuestGroupKeyword"]),
                (full.name, full.priority, full.quest_type, full.flags, full.@event, full.quest_group));
            Assert.Equal((null, 0L, "None", 0L, null, null), (bare.name, bare.priority, bare.quest_type, bare.flags, bare.@event, bare.quest_group));
        }

        [Fact]
        public async Task Quest_WithoutDnam_IsAnErrorNamingTheRecord()
        {
            var plugin = new TinyPlugin();
            plugin.AddQuest("QuestNoDnam", _ => { });

            var error = await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin));

            Assert.Contains("QuestNoDnam", Flatten(error), StringComparison.Ordinal);
        }

        [Fact]
        public async Task TextGlobals_KeepTheirOrderAndDuplicates()
        {
            var plugin = new TinyPlugin();
            var first = plugin.AddGlobal("GlobalFirst", mod => new GlobalShort(mod) { Data = 1 });
            var second = plugin.AddGlobal("GlobalSecond", mod => new GlobalShort(mod) { Data = 2 });
            AddQuest(plugin, "QuestText", quest =>
            {
                quest.TextDisplayGlobals.Add(new FormLink<IGlobalGetter>(second.FormKey));
                quest.TextDisplayGlobals.Add(new FormLink<IGlobalGetter>(first.FormKey));
                quest.TextDisplayGlobals.Add(new FormLink<IGlobalGetter>(second.FormKey));
            });

            using var connection = await LoadAsync(plugin);
            var rows = connection.Query<(long Ord, string Global)>("SELECT ord, global FROM quest_text_globals WHERE quest = @key ORDER BY ord", new { key = plugin["QuestText"] }).ToList();

            Assert.Equal([(0L, plugin["GlobalSecond"]), (1L, plugin["GlobalFirst"]), (2L, plugin["GlobalSecond"])], rows);
        }

        [Fact]
        public async Task Stages_KeepRawFlagsAndTheirLogEntriesInOrderWithConditions()
        {
            var plugin = new TinyPlugin();
            var follow = AddQuest(plugin, "QuestFollow");
            var quest = AddQuest(plugin, "QuestStaged", record =>
            {
                var startup = new QuestStage { Index = 10, Flags = QuestStage.Flag.RunOnStart };
                startup.LogEntries.Add(new QuestLogEntry { Flags = 0 });
                var finishing = new QuestLogEntry
                {
                    Flags = QuestLogEntry.Flag.CompleteQuest,
                    Entry = "Made up journal text.",
                };
                finishing.NextQuest.SetTo(follow.FormKey);
                finishing.Conditions.Add(StageDone(record.FormKey, 5));
                startup.LogEntries.Add(finishing);
                record.Stages.Add(startup);
                record.Stages.Add(new QuestStage { Index = 20, Flags = QuestStage.Flag.RunOnStop | QuestStage.Flag.KeepInstanceDataFromHereOn });
            });

            using var connection = await LoadAsync(plugin);
            var stages = connection.Query<(long Stage, long Flags)>("SELECT stage, flags FROM quest_stages WHERE quest = @key ORDER BY stage", new { key = quest.FormKey.ToString() }).ToList();
            var entries = connection.Query("SELECT * FROM quest_log_entries WHERE quest = @key ORDER BY stage, entry_index", new { key = quest.FormKey.ToString() }).ToList();
            var conditions = connection.Query("SELECT * FROM quest_log_entry_conditions").ToList();

            Assert.Equal([(10L, 2L), (20L, 4L | 8L)], stages);
            Assert.Equal(2, entries.Count);
            Assert.Equal((10L, 0L, 0L, null, null), (entries[0].stage, entries[0].entry_index, entries[0].flags, entries[0].text, entries[0].next_quest));
            Assert.Equal((10L, 1L, 1L, "Made up journal text.", plugin["QuestFollow"]), (entries[1].stage, entries[1].entry_index, entries[1].flags, entries[1].text, entries[1].next_quest));
            var condition = Assert.Single(conditions);
            Assert.Equal(((long)entries[1].id, 0L, GetStageDone, quest.FormKey.ToString(), 5L), ((long)condition.entry, (long)condition.ord, (long)condition.function, (string)condition.param1_record, (long)condition.param2_num));
        }

        [Fact]
        public async Task Stages_WithARepeatedIndex_AreAnErrorNamingTheRecord()
        {
            var plugin = new TinyPlugin();
            AddQuest(plugin, "QuestRepeatedStage", quest =>
            {
                quest.Stages.Add(new QuestStage { Index = 10 });
                quest.Stages.Add(new QuestStage { Index = 10 });
            });

            var error = await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin));

            Assert.Contains("QuestRepeatedStage", Flatten(error), StringComparison.Ordinal);
        }

        [Fact]
        public async Task Objectives_KeepTextRawFlagsTargetsAndTargetConditions()
        {
            var plugin = new TinyPlugin();
            var keyword = plugin.AddKeyword("TargetKeyword");
            var quest = AddQuest(plugin, "QuestObjectives", record =>
            {
                var shown = new QuestObjective { Index = 5, Flags = QuestObjective.Flag.OrWithPrevious, DisplayText = "Go somewhere made up." };
                var withKeyword = new QuestObjectiveTarget { AliasID = 3, Flags = Quest.TargetFlag.Hostile | Quest.TargetFlag.UseStraightLinePathing };
                withKeyword.Keyword.SetTo(keyword.FormKey);
                withKeyword.Conditions.Add(StageDone(record.FormKey, 2));
                shown.Targets.Add(withKeyword);
                shown.Targets.Add(new QuestObjectiveTarget { AliasID = 4 });
                record.Objectives.Add(shown);
                record.Objectives.Add(new QuestObjective { Index = 6 });
            });

            using var connection = await LoadAsync(plugin);
            string key = quest.FormKey.ToString();
            var objectives = connection.Query("SELECT * FROM quest_objectives WHERE quest = @key ORDER BY objective", new { key }).ToList();
            var targets = connection.Query("SELECT * FROM quest_objective_targets WHERE quest = @key ORDER BY objective, ord", new { key }).ToList();
            var conditions = connection.Query("SELECT * FROM quest_objective_target_conditions").ToList();

            Assert.Equal([(5L, 1L, "Go somewhere made up."), (6L, 0L, (string?)null)], objectives.Select(row => ((long)row.objective, (long)row.flags, (string?)row.text)));
            Assert.Equal([(5L, 0L, 3L, 2L | 4L, plugin["TargetKeyword"]), (5L, 1L, 4L, 0L, null)],
                targets.Select(row => ((long)row.objective, (long)row.ord, (long)row.alias, (long)row.flags, (string?)row.keyword)));
            Assert.Equal((long)targets[0].id, (long)Assert.Single(conditions).target);
        }

        [Fact]
        public async Task Conditions_OfTheQuestRecord_LandInTheDialogueAndEventTables()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "QuestWithConditions", record =>
            {
                record.DialogConditions.Add(StageDone(record.FormKey, 1));
                record.UnusedConditions = [StageDone(record.FormKey, 2), StageDone(record.FormKey, 3)];
            });

            using var connection = await LoadAsync(plugin);
            string key = quest.FormKey.ToString();

            Assert.Equal([1L], connection.Query<long>("SELECT param2_num FROM quest_dialogue_conditions WHERE quest = @key ORDER BY ord", new { key }));
            Assert.Equal([2L, 3L], connection.Query<long>("SELECT param2_num FROM quest_event_conditions WHERE quest = @key ORDER BY ord", new { key }));
        }

        [Fact]
        public async Task ReferenceAliases_EachFillShapeFillsOnlyItsOwnColumns()
        {
            var plugin = new TinyPlugin();
            var thing = plugin.AddKeyword("StandIn");
            var refType = plugin.AddLocationReferenceType("StandInRefType");
            var other = AddQuest(plugin, "OtherQuest");
            var quest = AddQuest(plugin, "QuestShapes", record => record.Aliases =
            [
                new QuestReferenceAlias { ID = 1, ForcedReference = { FormKey = thing.FormKey } },
                new QuestReferenceAlias { ID = 2, UniqueActor = { FormKey = thing.FormKey } },
                new QuestReferenceAlias { ID = 3, Location = LocationShape(thing, refType) },
                new QuestReferenceAlias { ID = 4, External = new ExternalAliasReference { Quest = { FormKey = other.FormKey }, AliasID = 9 } },
                new QuestReferenceAlias
                {
                    ID = 5,
                    CreateReferenceToObject = new CreateReferenceToObject
                    {
                        Object = { FormKey = thing.FormKey }, AliasID = 12, Create = CreateReferenceToObject.CreateEnum.In, Level = Level.Hard,
                    },
                },
                new QuestReferenceAlias { ID = 6, FindMatchingRefNearAlias = new FindMatchingRefNearAlias { AliasID = 8, Type = (FindMatchingRefNearAlias.TypeEnum)2 } },
                new QuestReferenceAlias { ID = 7, FindMatchingRefFromEvent = new FindMatchingRefFromEvent { FromEvent = new RecordType("TEST"), EventData = new byte[] { 0xAB, 0x01 } } },
                new QuestReferenceAlias { ID = 8, Conditions = { StageDone(other.FormKey, 1) } },
                new QuestReferenceAlias { ID = 9 },
            ]);

            using var connection = await LoadAsync(plugin);
            var aliases = AliasesById(connection, quest.FormKey.ToString());

            AssertFill(aliases[1], "forced", ("forced_ref", plugin["StandIn"]));
            AssertFill(aliases[2], "unique_actor", ("unique_actor", plugin["StandIn"]));
            AssertFill(aliases[3], "location_alias_ref", ("location_alias", 6L), ("location_keyword", plugin["StandIn"]), ("ref_type", plugin["StandInRefType"]));
            AssertFill(aliases[4], "external", ("external_quest", plugin["OtherQuest"]), ("external_alias", 9L));
            AssertFill(aliases[5], "create", ("create_object", plugin["StandIn"]), ("create_alias", 12L), ("create_mode", 0x8000L), ("create_level", 2L));
            AssertFill(aliases[6], "near_alias", ("near_alias", 8L), ("near_type", 2L));
            AssertFill(aliases[7], "from_event", ("event", "TEST"), ("event_data", "AB01"));
            AssertFill(aliases[8], "conditions");
            AssertFill(aliases[9], "none");
            Assert.All(aliases.Values, alias => Assert.Equal("reference", alias["kind"]));
        }

        static LocationAliasReference LocationShape(IKeywordGetter keyword, ILocationReferenceTypeGetter refType) => new()
        {
            AliasID = 6,
            Keyword = { FormKey = keyword.FormKey },
            RefType = { FormKey = refType.FormKey },
        };

        [Fact]
        public async Task LocationAliases_EachFillShapeFillsOnlyItsOwnColumns()
        {
            var plugin = new TinyPlugin();
            var place = plugin.AddLocation("StandInLocation", _ => { });
            var keyword = plugin.AddKeyword("StandInKeyword");
            var other = AddQuest(plugin, "OtherQuest");
            var quest = AddQuest(plugin, "QuestLocationShapes", record => record.Aliases =
            [
                new QuestLocationAlias { ID = 1, SpecificLocation = { FormKey = place.FormKey } },
                new QuestLocationAlias { ID = 2, ReferenceAliasLocation = new ReferenceAliasLocation { AliasID = 7, Keyword = { FormKey = keyword.FormKey } } },
                new QuestLocationAlias { ID = 3, ExternalAliasLocation = new ExternalAliasLocation { Quest = { FormKey = other.FormKey }, AliasID = 4 } },
                new QuestLocationAlias { ID = 4, FindMatchingRefFromEvent = new FindMatchingRefFromEvent { FromEvent = new RecordType("TEST") } },
                new QuestLocationAlias { ID = 5, ClosestToAlias = 2, Conditions = { StageDone(other.FormKey, 1) } },
            ]);

            using var connection = await LoadAsync(plugin);
            var aliases = AliasesById(connection, quest.FormKey.ToString());

            AssertFill(aliases[1], "specific_location", ("specific_location", plugin["StandInLocation"]));
            AssertFill(aliases[2], "alias_location", ("location_alias", 7L), ("location_keyword", plugin["StandInKeyword"]));
            AssertFill(aliases[3], "external", ("external_quest", plugin["OtherQuest"]), ("external_alias", 4L));
            AssertFill(aliases[4], "from_event", ("event", "TEST"));
            AssertFill(aliases[5], "conditions");
            Assert.Equal(2L, aliases[5]["closest_to_alias"]);
            Assert.All(aliases.Values, alias => Assert.Equal("location", alias["kind"]));
        }

        [Fact]
        public async Task AnAliasWithTwoFillShapes_IsAnErrorNamingTheQuestAndTheAlias()
        {
            var plugin = new TinyPlugin();
            var thing = plugin.AddKeyword("StandIn");
            AddQuest(plugin, "QuestTwoShapes", record => record.Aliases =
            [
                new QuestReferenceAlias { ID = 41, ForcedReference = { FormKey = thing.FormKey }, UniqueActor = { FormKey = thing.FormKey } },
            ]);

            var error = Flatten(await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin)));

            Assert.Contains("QuestTwoShapes", error, StringComparison.Ordinal);
            Assert.Contains("alias 41", error, StringComparison.Ordinal);
        }

        [Fact]
        public async Task ConditionsNextToAShape_DoNotChangeTheShape()
        {
            var aliases = await LoadAliasesAsync((plugin, quest) =>
            {
                var thing = plugin.AddKeyword("StandIn");
                quest.Aliases = [new QuestReferenceAlias { ID = 1, ForcedReference = { FormKey = thing.FormKey }, Conditions = { StageDone(quest.FormKey, 1) } }];
            });

            Assert.Equal("forced", aliases[1]["fill_type"]);
            Assert.Single(aliases);
        }

        [Fact]
        public async Task AliasConditions_AreKeyedByTheAliasRowNotByTheAliasId()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "QuestAliasConditions", record => record.Aliases =
            [
                new QuestReferenceAlias { ID = 7, Conditions = { StageDone(record.FormKey, 1) } },
                new QuestLocationAlias { ID = 2, Conditions = { StageDone(record.FormKey, 2), StageDone(record.FormKey, 3) } },
            ]);

            using var connection = await LoadAsync(plugin);
            var rows = connection.Query<(long AliasId, long Ord, long Stage)>(
                @"SELECT a.alias_id, c.ord, c.param2_num FROM quest_alias_conditions c JOIN quest_aliases a ON a.id = c.alias_row
                  WHERE a.quest = @key ORDER BY a.alias_id, c.ord", new { key = quest.FormKey.ToString() }).ToList();

            Assert.Equal([(2L, 0L, 2L), (2L, 1L, 3L), (7L, 0L, 1L)], rows);
        }

        [Fact]
        public async Task AliasRows_KeepRawFlagsNameOrderAndTheirSideLinks()
        {
            var plugin = new TinyPlugin();
            var thing = plugin.AddKeyword("StandIn");
            var message = plugin.AddMessage("DisplayMessage", record => record.Description = "Made up display text.");
            var quest = AddQuest(plugin, "QuestFlags", record => record.Aliases =
            [
                new QuestLocationAlias { ID = 20, Name = "Second Listed" },
                new QuestReferenceAlias
                {
                    ID = 10,
                    Name = "First Listed",
                    Flags = AQuestAlias.Flag.ReservesLocationOrReference | AQuestAlias.Flag.IsCompanion,
                    AliasIDToForceIntoWhenFilled = 20,
                    ClosestToAlias = 21,
                    DisplayName = { FormKey = message.FormKey },
                },
            ]);

            using var connection = await LoadAsync(plugin);
            var rows = connection.Query("SELECT * FROM quest_aliases WHERE quest = @key ORDER BY ord", new { key = quest.FormKey.ToString() }).ToList();

            Assert.Equal([20L, 10L], rows.Select(row => (long)row.alias_id));
            Assert.Equal((0L, null), (rows[0].flags, rows[0].display_name));
            Assert.Equal(("First Listed", (long)(0x1 | 0x800000), 20L, 21L, plugin["DisplayMessage"]),
                (rows[1].name, rows[1].flags, rows[1].force_into_alias, rows[1].closest_to_alias, rows[1].display_name));
        }

        [Fact]
        public async Task AliasForms_StoreEveryListAndSingleLinkUnderItsKind()
        {
            var plugin = new TinyPlugin();
            var a = plugin.AddKeyword("FormA");
            var b = plugin.AddKeyword("FormB");
            var quest = AddQuest(plugin, "QuestForms", record =>
            {
                var alias = new QuestReferenceAlias { ID = 1 };
                alias.Keywords = [new FormLink<IKeywordGetter>(b.FormKey), new FormLink<IKeywordGetter>(a.FormKey)];
                alias.Factions.Add(new FormLink<IFactionGetter>(a.FormKey));
                alias.Spells.Add(new FormLink<ISpellGetter>(b.FormKey));
                alias.PackageData.Add(new FormLink<IPackageGetter>(a.FormKey));
                alias.Items = [new ContainerEntry { Item = new ContainerItem { Item = new FormLink<IItemGetter>(b.FormKey), Count = 3 } }];
                alias.ForcedVoice.SetTo(a.FormKey);
                alias.DeathItem.SetTo(b.FormKey);
                alias.SpectatorOverridePackageList.SetTo(a.FormKey);
                alias.CombatOverridePackageList.SetTo(b.FormKey);
                alias.VoiceTypes.SetTo(a.FormKey);
                record.Aliases = [alias];
            });

            using var connection = await LoadAsync(plugin);
            var forms = connection.Query<(string Kind, long Ord, string Form, long? Count)>(
                @"SELECT f.kind, f.ord, f.form, f.count FROM quest_alias_forms f JOIN quest_aliases a ON a.id = f.alias_row
                  WHERE a.quest = @key ORDER BY f.kind, f.ord", new { key = quest.FormKey.ToString() }).ToList();

            Assert.Equal(
            [
                ("combat_override_list", 0L, plugin["FormB"], (long?)null),
                ("death_item", 0L, plugin["FormB"], null),
                ("faction", 0L, plugin["FormA"], null),
                ("forced_voice", 0L, plugin["FormA"], null),
                ("item", 0L, plugin["FormB"], 3L),
                ("keyword", 0L, plugin["FormB"], null),
                ("keyword", 1L, plugin["FormA"], null),
                ("package", 0L, plugin["FormA"], null),
                ("spectator_override_list", 0L, plugin["FormA"], null),
                ("spell", 0L, plugin["FormB"], null),
                ("voice_type", 0L, plugin["FormA"], null),
            ], forms);
        }

        [Fact]
        public async Task LinkedAliases_KeepKeywordAndTargetInOrderAndAllowNoKeyword()
        {
            var plugin = new TinyPlugin();
            var keyword = plugin.AddKeyword("LinkKeyword");
            var quest = AddQuest(plugin, "QuestLinks", record =>
            {
                var alias = new QuestReferenceAlias { ID = 1 };
                var keyed = new LinkedAlias { AliasID = 30 };
                keyed.Keyword.SetTo(keyword.FormKey);
                alias.LinkedAliases = [keyed, new LinkedAlias { AliasID = 31 }];
                record.Aliases = [alias];
            });

            using var connection = await LoadAsync(plugin);
            var rows = connection.Query<(long Ord, string? Keyword, long LinkedAlias)>(
                @"SELECT l.ord, l.keyword, l.linked_alias FROM quest_alias_linked_aliases l JOIN quest_aliases a ON a.id = l.alias_row
                  WHERE a.quest = @key ORDER BY l.ord", new { key = quest.FormKey.ToString() }).ToList();

            Assert.Equal([(0L, plugin["LinkKeyword"], 30L), (1L, (string?)null, 31L)], rows);
        }

        [Fact]
        public async Task CollectionMarkers_TurnTheReferenceAliasOfTheSameIdIntoOneCollectionRow()
        {
            var aliases = await LoadAliasesAsync((plugin, quest) =>
            {
                var thing = plugin.AddKeyword("StandIn");
                var collection = new QuestCollectionAlias();
                collection.Collection.Add(new CollectionAlias { AliasID = 15, MaxInitialFillCount = 6 });
                collection.Collection.Add(new CollectionAlias { AliasID = 17 });
                quest.Aliases =
                [
                    new QuestReferenceAlias { ID = 15, Name = "Crowd", ForcedReference = { FormKey = thing.FormKey } },
                    new QuestReferenceAlias { ID = 16 },
                    new QuestReferenceAlias { ID = 17 },
                    collection,
                ];
            });

            Assert.Equal([15L, 16L, 17L], aliases.Keys.Order());
            Assert.Equal(("collection", "forced", "Crowd", 6L), (aliases[15]["kind"], aliases[15]["fill_type"], aliases[15]["name"], aliases[15]["max_initial_fill"]));
            Assert.Equal(("reference", null), (aliases[16]["kind"], aliases[16]["max_initial_fill"]));
            Assert.Equal(("collection", null), (aliases[17]["kind"], aliases[17]["max_initial_fill"]));
            Assert.Equal([0L, 1L, 2L], aliases.OrderBy(entry => entry.Key).Select(entry => (long)entry.Value["ord"]!));
        }

        [Fact]
        public async Task ACollectionMarkerWithoutAReferenceAlias_IsAnErrorNamingTheRecord()
        {
            var plugin = new TinyPlugin();
            AddQuest(plugin, "QuestOrphanMarker", record =>
            {
                var collection = new QuestCollectionAlias();
                collection.Collection.Add(new CollectionAlias { AliasID = 9 });
                record.Aliases = [new QuestReferenceAlias { ID = 1 }, collection];
            });

            var error = await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin));

            Assert.Contains("QuestOrphanMarker", Flatten(error), StringComparison.Ordinal);
        }

        [Fact]
        public async Task CollectionMarkersOfOneAliasWithDifferentCounts_AreAnErrorNamingTheRecord()
        {
            var plugin = new TinyPlugin();
            AddQuest(plugin, "QuestConflictingMarkers", record =>
            {
                var collection = new QuestCollectionAlias();
                collection.Collection.Add(new CollectionAlias { AliasID = 3, MaxInitialFillCount = 6 });
                collection.Collection.Add(new CollectionAlias { AliasID = 3, MaxInitialFillCount = 7 });
                record.Aliases = [new QuestReferenceAlias { ID = 3 }, collection];
            });

            var error = await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin));

            Assert.Contains("QuestConflictingMarkers", Flatten(error), StringComparison.Ordinal);
        }

        [Fact]
        public async Task AliasesWithTheSameId_AreAnErrorNamingTheRecord()
        {
            var plugin = new TinyPlugin();
            AddQuest(plugin, "QuestRepeatedAlias", record => record.Aliases =
            [
                new QuestReferenceAlias { ID = 5 },
                new QuestLocationAlias { ID = 5 },
            ]);

            var error = await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin));

            Assert.Contains("QuestRepeatedAlias", Flatten(error), StringComparison.Ordinal);
        }

        [Fact]
        public async Task Scenes_StoreTheirParentQuestAndNullWhenTheRecordNamesNone()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "QuestWithScenes");
            plugin.AddScene(quest, "SceneWithQuest", scene => scene.Quest.SetTo(quest.FormKey));
            plugin.AddScene(quest, "SceneWithoutQuest");

            using var connection = await LoadAsync(plugin);
            var rows = connection.Query<(string FormKey, string? Quest)>("SELECT form_key, quest FROM scenes").ToDictionary(row => row.FormKey, row => row.Quest);

            Assert.Equal(plugin["QuestWithScenes"], rows[plugin["SceneWithQuest"]]);
            Assert.Null(rows[plugin["SceneWithoutQuest"]]);
        }

        [Fact]
        public async Task Messages_StoreTheirBodyTextAndNoBodyWhenBlank()
        {
            var plugin = new TinyPlugin();
            plugin.AddMessage("MessageWithBody", message => message.Description = "Made up body text.");
            plugin.AddMessage("MessageBlank", message => message.Description = "");

            using var connection = await LoadAsync(plugin);

            Assert.Equal("Made up body text.", connection.ExecuteScalar<string>("SELECT body FROM messages WHERE form_key = @key", new { key = plugin["MessageWithBody"] }));
            Assert.Null(connection.ExecuteScalar<string?>("SELECT body FROM messages WHERE form_key = @key", new { key = plugin["MessageBlank"] }));
        }

        [Fact]
        public async Task LocationLists_KeepEveryListWithItsActorScopeAndColumns()
        {
            var plugin = new TinyPlugin();
            var type = plugin.AddLocationReferenceType("ListRefType");
            var npc = plugin.AddNpc("ListNpc");
            var home = plugin.AddLocation("HomeLocation", _ => { });
            var marker = plugin.AddKeyword("StandInRef");
            plugin.AddLocation("ListedLocation", location =>
            {
                location.ActorCellStaticReferences = [StaticEntry(type, marker, home, 3, -4)];
                location.LocationCellStaticReferences = [StaticEntry(type, marker, home, 5, 6), StaticEntry(type, marker, home, 7, 8)];
                location.ReferenceCellStaticReferences = [new FormLink<IPlacedSimpleGetter>(marker.FormKey)];
                location.ActorCellUniques = [UniqueEntry(npc, marker, home)];
                location.ReferenceCellUnique = [new FormLink<INpcGetter>(npc.FormKey)];
                location.LocationCellPersistentReferences = [PersistentEntry(marker, home, 9, 10)];
                location.ReferenceCellPersistentReferences = [new FormLink<IPlacedSimpleGetter>(marker.FormKey)];
            });

            using var connection = await LoadAsync(plugin);
            var rows = connection.Query("SELECT * FROM location_ref_entries WHERE location = @key ORDER BY list, is_actor, ord", new { key = plugin["ListedLocation"] })
                .Select(row => (IDictionary<string, object?>)row).ToList();

            Assert.Equal(
            [
                "persistent||0|ref=Marker",
                "persistent|0|0|ref=Marker|at=Home|grid=9,10",
                "static||0|ref=Marker",
                "static|0|0|ref=Marker|type=Type|at=Home|grid=5,6",
                "static|0|1|ref=Marker|type=Type|at=Home|grid=7,8",
                "static|1|0|ref=Marker|type=Type|at=Home|grid=3,-4",
                "unique||0|actor=Npc",
                "unique|1|0|ref=Marker|at=Home|actor=Npc",
            ], rows.Select(row => Describe(row, plugin)));
        }

        static string Describe(IDictionary<string, object?> row, TinyPlugin plugin)
        {
            string Name(object? key) => key is string text
                ? plugin.FormKeys.Single(entry => entry.Value == text).Key switch
                {
                    "StandInRef" => "Marker",
                    "HomeLocation" => "Home",
                    "ListRefType" => "Type",
                    "ListNpc" => "Npc",
                    var other => other,
                }
                : "";
            var parts = new List<string> { (string)row["list"]!, row["is_actor"]?.ToString() ?? "", row["ord"]!.ToString()! };
            if (row["ref"] is not null) parts.Add("ref=" + Name(row["ref"]));
            if (row["ref_type"] is not null) parts.Add("type=" + Name(row["ref_type"]));
            if (row["at_location"] is not null) parts.Add("at=" + Name(row["at_location"]));
            if (row["grid_x"] is not null) parts.Add($"grid={row["grid_x"]},{row["grid_y"]}");
            if (row["actor_base"] is not null) parts.Add("actor=" + Name(row["actor_base"]));
            return string.Join('|', parts);
        }

        static LocationCellStaticReference StaticEntry(ILocationReferenceTypeGetter type, IKeywordGetter marker, ILocationGetter location, short x, short y) => new()
        {
            LocationRefType = { FormKey = type.FormKey },
            Marker = { FormKey = marker.FormKey },
            Location = { FormKey = location.FormKey },
            Grid = new P2Int16(x, y),
        };

        static LocationCellUnique UniqueEntry(INpcGetter actor, IKeywordGetter reference, ILocationGetter location) => new()
        {
            Actor = { FormKey = actor.FormKey },
            Ref = { FormKey = reference.FormKey },
            Location = { FormKey = location.FormKey },
        };

        static LocationReference PersistentEntry(IKeywordGetter reference, ILocationGetter location, short x, short y) => new()
        {
            Actor = { FormKey = reference.FormKey },
            Location = { FormKey = location.FormKey },
            Grid = new P2Int16(x, y),
        };

        static FormLink<ILocationReferenceTypeGetter> Type(ILocationReferenceTypeGetter type) => new(type.FormKey);

        static TinyPlugin PluginWithRefTypes()
        {
            var plugin = new TinyPlugin();
            plugin.AddWorldspace("FixtureWorld");
            var typeA = plugin.AddLocationReferenceType("TypeA");
            var typeB = plugin.AddLocationReferenceType("TypeB");
            plugin.AddStatic("Rock", "rock.nif");
            var npc = plugin.AddNpc("Walker");
            plugin.PlaceInExterior("RefTwoTypes", "Rock", placed => placed.LocationRefTypes = [Type(typeA), Type(typeB)]);
            plugin.PlaceNpcInExterior("RefActor", npc.FormKey, placed => placed.LocationRefTypes = [Type(typeB)]);
            plugin.PlaceInPersistentCell("RefPersistent", "Rock", placed => placed.LocationRefTypes = [Type(typeA)]);
            plugin.PlaceInInterior("RefInterior", "Rock", placed => placed.LocationRefTypes = [Type(typeB)]);
            plugin.PlaceInExterior("RefNoTypes", "Rock");
            plugin.PlaceBaselessInExterior("RefBaseless").LocationRefTypes = [Type(typeA)];
            return plugin;
        }

        [Fact]
        public async Task PlacedLocationRefTypes_ListTheTypesOfEveryKeptReferenceInOrder()
        {
            var plugin = PluginWithRefTypes();

            using var connection = await LoadAsync(plugin);
            var rows = connection.Query<(string Ref, long Ord, string RefType)>("SELECT ref, ord, ref_type FROM placed_location_ref_types").ToList();

            Assert.Equal(
                new[]
                {
                    (plugin["RefActor"], 0L, plugin["TypeB"]),
                    (plugin["RefInterior"], 0L, plugin["TypeB"]),
                    (plugin["RefPersistent"], 0L, plugin["TypeA"]),
                    (plugin["RefTwoTypes"], 0L, plugin["TypeA"]),
                    (plugin["RefTwoTypes"], 1L, plugin["TypeB"]),
                }.OrderBy(row => row),
                rows.OrderBy(row => row));
        }

        [Fact]
        public void PlacedLocationRefTypesTable_IsItsOwnJobThatReloadsNeitherCellsNorRecords()
        {
            var plan = TableReloadPlan.Create(["placed_location_ref_types"]);

            Assert.Equal(["placed_location_ref_types"], plan.Tables);
            Assert.Empty(plan.RecordTypes);
            Assert.False(plan.NeedsRawScans);
        }

        [Fact]
        public async Task ReloadingThePlacedLocationRefTypes_RefillsThemWithoutRunningTheCellsJob()
        {
            var plugin = PluginWithRefTypes();
            string esmPath = Path.Combine(_directory.Path, TinyPlugin.PluginFileName);
            using (await LoadAsync(plugin)) { }
            using (var connection = Open())
            {
                connection.Execute("DELETE FROM placed_location_ref_types");
                connection.Execute("UPDATE placed_objects SET base_object = 'untouched by the reload'");
            }

            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(esmPath, TableReloadPlan.Create(["placed_location_ref_types"]), TestContext.Current.CancellationToken);

            using var reloaded = Open();
            Assert.Equal(5, reloaded.ExecuteScalar<long>("SELECT COUNT(*) FROM placed_location_ref_types"));
            Assert.True(reloaded.ExecuteScalar<long>("SELECT COUNT(*) FROM placed_objects") > 0);
            Assert.Equal(0, reloaded.ExecuteScalar<long>("SELECT COUNT(*) FROM placed_objects WHERE base_object <> 'untouched by the reload'"));
        }

        [Fact]
        public void QuestTables_ReloadTogetherWithoutCellsOrRawScans()
        {
            var plan = TableReloadPlan.Create(["quest_alias_forms"]);

            Assert.Equal(["QUST"], plan.RecordTypes);
            Assert.False(plan.NeedsRawScans);
            Assert.Contains("quests", plan.Tables);
            Assert.Contains("quest_aliases", plan.Tables);
            Assert.Contains("quest_event_conditions", plan.Tables);
            Assert.DoesNotContain("cells", plan.Tables);
        }

        [Fact]
        public void LocationRefEntriesTable_ReloadsWithTheLocations()
        {
            var plan = TableReloadPlan.Create(["location_ref_entries"]);

            Assert.Equal(["location_ref_entries", "locations"], plan.Tables);
            Assert.Equal(["LCTN"], plan.RecordTypes);
        }

        [Fact]
        public void ConditionMapper_StoresParameterLinksOnlyForFormParameters()
        {
            var link = new FormLink<IFallout4MajorRecordGetter>(FormKey.Factory("0ABCDE:Fixture.esm"));
            ConditionFloat WithParameters(Condition.Function function) => new()
            {
                Data = new FunctionConditionData { Function = function, ParameterOneRecord = link, ParameterTwoRecord = link },
                CompareOperator = CompareOperator.EqualTo,
                ComparisonValue = 1f,
            };

            var stageDone = ConditionMapper.Map(WithParameters(Condition.Function.GetStageDone), "subject");
            var eventData = ConditionMapper.Map(WithParameters(Condition.Function.GetEventData), "subject");
            var globalValue = ConditionMapper.Map(WithParameters(Condition.Function.GetGlobalValue), "subject");

            Assert.Equal(("0ABCDE:Fixture.esm", null), (stageDone.Param1Record, stageDone.Param2Record));
            Assert.Equal((null, "0ABCDE:Fixture.esm"), (eventData.Param1Record, eventData.Param2Record));
            Assert.Equal(("0ABCDE:Fixture.esm", null), (globalValue.Param1Record, globalValue.Param2Record));
        }

        [Fact]
        public async Task Globals_StoreWhetherTheRecordIsConstant()
        {
            var plugin = new TinyPlugin();
            plugin.AddGlobal("GlobalFixed", mod => new GlobalShort(mod) { Data = 1, MajorFlags = Global.MajorFlag.Constant });
            plugin.AddGlobal("GlobalChanging", mod => new GlobalShort(mod) { Data = 2 });

            using var connection = await LoadAsync(plugin);

            Assert.Equal([(0L, 2.0), (1L, 1.0)],
                connection.Query<(long Constant, double Value)>("SELECT constant, value FROM globals ORDER BY editor_id"));
        }

        [Fact]
        public async Task Packages_StoreTheirOwnerQuestAndNullWhenTheyNameNone()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "PackageQuest");
            plugin.AddPackage("PackageOwned", package => package.OwnerQuest.SetTo(quest.FormKey));
            plugin.AddPackage("PackageFree", _ => { });

            using var connection = await LoadAsync(plugin);

            Assert.Equal(plugin["PackageQuest"], connection.ExecuteScalar<string>("SELECT owner_quest FROM packages WHERE form_key = @key", new { key = plugin["PackageOwned"] }));
            Assert.Null(connection.ExecuteScalar<string?>("SELECT owner_quest FROM packages WHERE form_key = @key", new { key = plugin["PackageFree"] }));
        }

        [Fact]
        public async Task DialogTopics_StoreTheirQuestAndEachInfoItsTopic()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "DialogQuest");
            var topic = plugin.AddDialogTopic(quest, "TopicWithInfos", record => record.Quest.SetTo(quest.FormKey));
            plugin.AddDialogResponses(topic, "InfoOne");
            plugin.AddDialogResponses(topic, "InfoTwo");
            plugin.AddDialogTopic(quest, "TopicEmpty", record => record.Quest.SetTo(quest.FormKey));

            using var connection = await LoadAsync(plugin);

            Assert.Equal(plugin["DialogQuest"], connection.ExecuteScalar<string>("SELECT quest FROM dialog_topics WHERE form_key = @key", new { key = plugin["TopicWithInfos"] }));
            Assert.Equal(new[] { (plugin["InfoOne"], plugin["TopicWithInfos"]), (plugin["InfoTwo"], plugin["TopicWithInfos"]) }.Order(),
                connection.Query<(string Info, string Topic)>("SELECT form_key, topic FROM topic_infos").Order());
            Assert.Equal(2, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM dialog_responseses"));
        }

        [Fact]
        public void TopicInfosTable_ReloadsWithTheTopicsUnderTheirRecordType()
        {
            var plan = TableReloadPlan.Create(["topic_infos"]);

            Assert.Equal(["dialog_topics", "info_responses", "topic_info_conditions", "topic_infos"], plan.Tables);
            Assert.Equal(["DIAL"], plan.RecordTypes);
        }

        [Fact]
        public async Task PlacedLocationRefTypes_IncludeTrapKindReferencesThatOwnNoPlacedObjectRow()
        {
            var plugin = new TinyPlugin();
            plugin.AddWorldspace("FixtureWorld");
            var typeA = plugin.AddLocationReferenceType("HazardTypeA");
            var typeB = plugin.AddLocationReferenceType("HazardTypeB");
            plugin.PlaceHazardInExterior("HazardRef", hazard => hazard.LocationRefTypes = [Type(typeA), Type(typeB)]);
            plugin.PlaceHazardInExterior("HazardDeleted", hazard =>
            {
                hazard.MajorRecordFlagsRaw |= RecordFlags.Deleted;
                hazard.LocationRefTypes = [Type(typeA)];
            });

            using var connection = await LoadAsync(plugin);

            Assert.Equal([(plugin["HazardRef"], 0L, plugin["HazardTypeA"]), (plugin["HazardRef"], 1L, plugin["HazardTypeB"])],
                connection.Query<(string Ref, long Ord, string RefType)>("SELECT ref, ord, ref_type FROM placed_location_ref_types ORDER BY ord"));
        }

        static readonly FormKey RootParent = FormKey.Factory("00005B:Fallout4.esm");

        [Fact]
        public async Task StoryNodes_StoreKindTreeLinksRawFlagsAndEventCodeUnderTheirRecordTypes()
        {
            var plugin = new TinyPlugin();
            var questA = AddQuest(plugin, "StoryQuestA");
            var questB = AddQuest(plugin, "StoryQuestB");
            var events = plugin.AddStoryEventNode("StoryEvent", node =>
            {
                node.Parent.SetTo(RootParent);
                node.Type = StoryManagerEventNode.Types.ChangeLocationEvent;
            });
            var branch = plugin.AddStoryBranchNode("StoryBranch", node =>
            {
                node.Parent.SetTo(events.FormKey);
                node.Flags = AStoryManagerNode.Flag.Random | AStoryManagerNode.Flag.WarnIfNoChildQuestStarted;
                node.MaxConcurrentQuests = 2;
            });
            plugin.AddStoryQuestNode("StoryQuestNode", node =>
            {
                node.Parent.SetTo(branch.FormKey);
                node.PreviousSibling.SetTo(FormKey.Factory("0FFF00:Fixture.esm"));
                node.Flags = AStoryManagerNode.Flag.Random;
                node.QuestFlags = StoryManagerQuestNode.QuestFlag.DoAllBeforeRepeating | StoryManagerQuestNode.QuestFlag.SharesEvent;
                node.MaxNumQuestsToRun = 4;
                node.HoursUntilReset = 0.5f;
                node.Quests.Add(new StoryManagerQuest { Quest = { FormKey = questB.FormKey }, HoursUntilReset = 24f });
                node.Quests.Add(new StoryManagerQuest { Quest = { FormKey = questA.FormKey } });
            });

            using var connection = await LoadAsync(plugin);
            IDictionary<string, object?> Node(string editorId) =>
                (IDictionary<string, object?>)connection.QuerySingle("SELECT * FROM story_manager_nodes WHERE form_key = @key", new { key = plugin[editorId] });

            var eventRow = Node("StoryEvent");
            Assert.Equal(("event", null, 0L, null, "CLOC"), (eventRow["kind"], eventRow["parent"], eventRow["flags"], eventRow["quest_flags"], eventRow["event"]));
            var branchRow = Node("StoryBranch");
            Assert.Equal(("branch", plugin["StoryEvent"], 3L, 2L, null), (branchRow["kind"], branchRow["parent"], branchRow["flags"], branchRow["max_concurrent_quests"], branchRow["event"]));
            var questRow = Node("StoryQuestNode");
            Assert.Equal(("quest", plugin["StoryBranch"], "0FFF00:Fixture.esm", 1L, 3L), (questRow["kind"], questRow["parent"], questRow["previous_sibling"], questRow["flags"], questRow["quest_flags"]));
            Assert.Equal((4L, 0.5, null), (questRow["max_quests_to_run"], questRow["hours_until_reset"], questRow["event"]));
            Assert.Equal(["SMBN", "SMEN", "SMQN"], connection.Query<string>("SELECT record_type FROM records WHERE editor_id LIKE 'Story%' AND record_type LIKE 'SM%' ORDER BY record_type"));

            var quests = connection.Query<(long Ord, string Quest, long? Flags, double? Hours)>(
                "SELECT ord, quest, flags, hours_until_reset FROM story_manager_node_quests WHERE node = @key ORDER BY ord", new { key = plugin["StoryQuestNode"] }).ToList();
            Assert.Equal([(0L, plugin["StoryQuestB"], (long?)null, (double?)576.0), (1L, plugin["StoryQuestA"], null, null)], quests);
        }

        [Fact]
        public async Task StoryNodeConditions_KeepTheEventDataFunctionAndItsPackedParameterInOrder()
        {
            var plugin = new TinyPlugin();
            plugin.AddStoryBranchNode("StoryConditioned", node =>
            {
                node.Conditions.Add(new ConditionFloat
                {
                    Data = new FunctionConditionData
                    {
                        Function = Condition.Function.GetEventData,
                        ParameterOneNumber = 0x314B0002,
                        RunOnType = Condition.RunOnType.EventData,
                    },
                    CompareOperator = CompareOperator.EqualTo,
                    ComparisonValue = 1f,
                });
                node.Conditions.Add(new ConditionFloat
                {
                    Data = new FunctionConditionData { Function = Condition.Function.GetGraphVariableFloat, ParameterOneString = "Made_Up_Var" },
                    CompareOperator = CompareOperator.EqualTo,
                    ComparisonValue = 0f,
                });
            });

            using var connection = await LoadAsync(plugin);
            var rows = connection.Query("SELECT * FROM story_manager_node_conditions WHERE node = @key ORDER BY ord", new { key = plugin["StoryConditioned"] }).ToList();

            Assert.Equal(2, rows.Count);
            Assert.Equal(((long)Condition.Function.GetEventData, (long)Condition.RunOnType.EventData, 0x314B0002L),
                ((long)rows[0].function, (long)rows[0].run_on, (long)rows[0].param1_num));
            Assert.Equal(((long)Condition.Function.GetGraphVariableFloat, "Made_Up_Var"), ((long)rows[1].function, (string)rows[1].param1_string));
        }

        [Fact]
        public async Task StoryQuestNode_WithAMasterByteBeyondItsMasters_ResolvesToAQuestOfTheFile()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "StoryQuestPatched");
            plugin.AddStoryQuestNode("StoryNodePatched", node => node.Quests.Add(new StoryManagerQuest { Quest = { FormKey = quest.FormKey } }));
            string path = plugin.Write(_directory.Path);
            byte[] bytes = File.ReadAllBytes(path);
            int at = bytes.AsSpan().IndexOf("NNAM"u8);
            Assert.True(at >= 0);
            const int formIdTopByte = 4 + 2 + 3;
            Assert.Equal(0, bytes[at + formIdTopByte]);
            bytes[at + formIdTopByte] = 1;
            File.WriteAllBytes(path, bytes);
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(path, ct: TestContext.Current.CancellationToken);

            using var connection = Open();

            Assert.Equal(plugin["StoryQuestPatched"], connection.ExecuteScalar<string>("SELECT quest FROM story_manager_node_quests WHERE node = @key", new { key = plugin["StoryNodePatched"] }));
        }

        [Fact]
        public void StoryManagerTables_ReloadTogetherUnderTheirThreeRecordTypes()
        {
            var plan = TableReloadPlan.Create(["story_manager_node_quests"]);

            Assert.Equal(["story_manager_node_conditions", "story_manager_node_quests", "story_manager_nodes"], plan.Tables);
            Assert.Equal(["SMEN", "SMBN", "SMQN"], plan.RecordTypes);
            Assert.False(plan.NeedsRawScans);
        }
    }
}
