using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using InstallerTests.Support;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    // ESMLoader.ReloadTablesAsync against a copy of the freshly loaded fixture database: only the planned tables
    // (and their records rows) are rebuilt, inside one transaction.
    [Collection(FixtureEsm.Name)]
    public sealed class EsmTableReloadTests : IDisposable
    {
        readonly LoadedFixtureDatabase _fixture;
        readonly TempDirectory _directory = new();
        readonly string _dbPath;

        public EsmTableReloadTests(LoadedFixtureDatabase fixture)
        {
            _fixture = fixture;
            _dbPath = Path.Combine(_directory.Path, "data.db");
            fixture.CopyDatabaseTo(_dbPath);
        }

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(_dbPath);
            _directory.Dispose();
        }

        Task Reload(params string[] tables) =>
            new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(_fixture.EsmPath, TableReloadPlan.Create(tables), TestContext.Current.CancellationToken);

        SqliteConnection Open()
        {
            var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = _dbPath, Pooling = false }.ToString());
            connection.Open();
            return connection;
        }

        T Scalar<T>(string sql, object? parameters = null)
        {
            using var connection = Open();
            return connection.QuerySingle<T>(sql, parameters);
        }

        void Execute(string sql)
        {
            using var connection = Open();
            connection.Execute(sql);
        }

        List<string> Dump(string sql)
        {
            using var connection = Open();
            return connection.Query(sql).Select(row => string.Join("|", ((IDictionary<string, object?>)row).Values)).ToList();
        }

        [Fact]
        public async Task Reload_Statics_RemovesStaleRowsAndRestoresEditedOnes()
        {
            Execute("INSERT INTO records (form_key, record_type, editor_id, source_plugin) VALUES ('0FFFFF:Fixture.esm', 'STAT', 'Stale', 'Fixture.esm')");
            Execute("INSERT INTO statics (form_key, editor_id, model_path) VALUES ('0FFFFF:Fixture.esm', 'Stale', 'stale.nif')");
            Execute($"UPDATE statics SET model_path = 'tampered.nif' WHERE form_key = '{_fixture.KeyOf("WallStatic")}'");

            await Reload("statics");

            Assert.Equal(0, Scalar<long>("SELECT COUNT(*) FROM statics WHERE form_key = '0FFFFF:Fixture.esm'"));
            Assert.Equal(0, Scalar<long>("SELECT COUNT(*) FROM records WHERE form_key = '0FFFFF:Fixture.esm'"));
            Assert.Equal(LoadedFixtureDatabase.ModelOfWall,
                Scalar<string>("SELECT model_path FROM statics WHERE form_key = @key", new { key = _fixture.KeyOf("WallStatic") }));
        }

        [Fact]
        public async Task Reload_PrintsTheReadFailuresItTolerated_AndClearsTheTally()
        {
            var loader = new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() };
            loader.ReadFailures.Record("TEST site", new InvalidCastException("not a number"), "0ABCDE:Fixture.esm");
            var printed = new StringWriter();

            using (FlowConsole.RedirectOut(printed))
                await loader.ReloadTablesAsync(_fixture.EsmPath, TableReloadPlan.Create(["statics"]), TestContext.Current.CancellationToken);

            Assert.Contains("WARNING: 1 unreadable reads at TEST site (first: 0ABCDE:Fixture.esm - InvalidCastException: not a number)", printed.ToString(), StringComparison.Ordinal);
            Assert.Equal(0, loader.ReadFailures.Total);
        }

        [Fact]
        public async Task Reload_ObjectModifications_ResolvesAttachPointNamesFromTheKeywordsAlreadyInTheDatabase()
        {
            Execute("UPDATE object_modifications SET attach_point_name = NULL, attach_parent_slots = NULL");

            await Reload("object_modifications");

            Assert.Equal(LoadedFixtureDatabase.GripAttachPoint,
                Scalar<string>("SELECT attach_point_name FROM object_modifications WHERE form_key = @key", new { key = _fixture.KeyOf("ModGrip") }));
            Assert.Equal($"[\"{LoadedFixtureDatabase.MuzzleAttachPoint}\",\"{LoadedFixtureDatabase.GripAttachPoint}\"]",
                Scalar<string>("SELECT attach_parent_slots FROM object_modifications WHERE form_key = @key", new { key = _fixture.KeyOf("ModGrip") }));
        }

        [Fact]
        public async Task Reload_Statics_LeavesOtherTablesAndTheirRecordsRowsAlone()
        {
            Execute($"UPDATE lights SET radius = 1 WHERE form_key = '{_fixture.KeyOf("LampLight")}'");
            long placedBefore = Scalar<long>("SELECT COUNT(*) FROM placed_objects");
            long recordsOfOtherTypesBefore = Scalar<long>("SELECT COUNT(*) FROM records WHERE record_type <> 'STAT'");

            await Reload("statics");

            Assert.Equal(1.0, Scalar<double>("SELECT radius FROM lights"));
            Assert.Equal(placedBefore, Scalar<long>("SELECT COUNT(*) FROM placed_objects"));
            Assert.Equal(recordsOfOtherTypesBefore, Scalar<long>("SELECT COUNT(*) FROM records WHERE record_type <> 'STAT'"));
        }

        [Fact]
        public async Task Reload_Cells_RebuildsPlacedObjectsIdenticallyIncludingResolvedVisibility()
        {
            var before = Dump("SELECT * FROM placed_objects ORDER BY form_key");
            Execute("UPDATE placed_objects SET initially_hidden = 1, position_x = -1, scale = 9");
            Execute("DELETE FROM placed_teleports");

            await Reload("cells");

            Assert.Equal(before, Dump("SELECT * FROM placed_objects ORDER BY form_key"));
            Assert.Equal(2, Scalar<long>("SELECT COUNT(*) FROM placed_teleports"));
            Assert.Equal(1, Scalar<long>("SELECT COUNT(*) FROM landscapes"));
        }

        [Fact]
        public async Task Reload_Cells_KeepsCellRowsAndWorldspacePersistentFlag()
        {
            await Reload("cells");

            Assert.Equal(1, Scalar<long>("SELECT is_worldspace_persistent_cell FROM cells WHERE editor_id = 'FixtureWorldTopCell'"));
            Assert.Equal(3, Scalar<long>("SELECT COUNT(*) FROM cells"));
        }

        [Fact]
        public async Task Reload_CellsAndRegions_FillsTheDisplayNamesAndMapColumns()
        {
            Execute("UPDATE cells SET name = NULL");
            Execute("UPDATE regions SET name = NULL, map_priority = NULL");

            await Reload("cells", "regions");

            Assert.Equal(LoadedFixtureDatabase.InteriorName, Scalar<string>("SELECT name FROM cells WHERE form_key = @key", new { key = _fixture.KeyOf("FixtureInterior") }));
            Assert.Equal((LoadedFixtureDatabase.MapRegionName, (long)LoadedFixtureDatabase.MapRegionPriority),
                Scalar<(string, long)>("SELECT name, map_priority FROM regions WHERE form_key = @key", new { key = _fixture.KeyOf("MapRegion") }));
        }

        [Fact]
        public async Task Reload_CellsAndRegions_AddsTheColumnsAnOlderDatabaseLacks()
        {
            Execute("ALTER TABLE cells DROP COLUMN name");
            Execute("ALTER TABLE regions DROP COLUMN map_priority");

            await Reload("cells", "regions");

            Assert.Equal(LoadedFixtureDatabase.InteriorName, Scalar<string>("SELECT name FROM cells WHERE form_key = @key", new { key = _fixture.KeyOf("FixtureInterior") }));
            Assert.Equal((long)LoadedFixtureDatabase.MapRegionPriority, Scalar<long>("SELECT map_priority FROM regions WHERE form_key = @key", new { key = _fixture.KeyOf("MapRegion") }));
        }

        [Fact]
        public async Task Reload_NpcFactions_ReplacesTamperedRowsWithTheRecordLists()
        {
            var before = Dump("SELECT * FROM npc_factions ORDER BY npc, faction");
            Execute("DELETE FROM npc_factions");
            Execute("INSERT INTO npc_factions (npc, faction, rank) VALUES ('0FFFFF:Fixture.esm', '0FFFFE:Fixture.esm', 9)");

            await Reload("npc_factions");

            Assert.Equal(before, Dump("SELECT * FROM npc_factions ORDER BY npc, faction"));
            Assert.NotEmpty(before);
        }

        [Fact]
        public async Task Reload_MiscComponents_ReplacesTamperedRowsWithTheRecordLists()
        {
            var before = Dump("SELECT * FROM misc_components ORDER BY form_key, component");
            Execute("UPDATE misc_components SET count = 999");

            await Reload("misc_components");

            Assert.Equal(before, Dump("SELECT * FROM misc_components ORDER BY form_key, component"));
            Assert.NotEmpty(before);
        }

        [Fact]
        public async Task Reload_Items_AddsTheMarkerColumnAnOlderDatabaseLacks()
        {
            Execute("ALTER TABLE items DROP COLUMN is_marker");

            await Reload("items");

            Assert.Equal(1, Scalar<long>("SELECT is_marker FROM items WHERE form_key = @key", new { key = _fixture.KeyOf("MarkerMisc") }));
        }

        [Fact]
        public async Task Reload_Cells_AddsTheItemReferenceColumnsAnOlderDatabaseLacks()
        {
            var before = Dump("SELECT form_key, item_count, owner, leveled_item FROM placed_objects ORDER BY form_key");
            Execute("ALTER TABLE placed_objects DROP COLUMN item_count");
            Execute("ALTER TABLE placed_objects DROP COLUMN owner");
            Execute("ALTER TABLE placed_objects DROP COLUMN leveled_item");

            await Reload("cells");

            Assert.Equal(before, Dump("SELECT form_key, item_count, owner, leveled_item FROM placed_objects ORDER BY form_key"));
            Assert.Equal(_fixture.KeyOf("CellFaction"), Scalar<string>("SELECT owner FROM placed_objects WHERE form_key = @key", new { key = _fixture.KeyOf("CellOwnedRef") }));
        }

        [Fact]
        public async Task Reload_Cells_AddsTheLockColumnsAnOlderDatabaseLacks()
        {
            var before = Dump("SELECT form_key, lock_level, lock_key, lock_flags FROM placed_objects ORDER BY form_key");
            Execute("ALTER TABLE placed_objects DROP COLUMN lock_level");
            Execute("ALTER TABLE placed_objects DROP COLUMN lock_key");
            Execute("ALTER TABLE placed_objects DROP COLUMN lock_flags");

            await Reload("cells");

            Assert.Equal(before, Dump("SELECT form_key, lock_level, lock_key, lock_flags FROM placed_objects ORDER BY form_key"));
            Assert.Equal((long)LoadedFixtureDatabase.FixtureLockLevel, Scalar<long>("SELECT lock_level FROM placed_objects WHERE form_key = @key", new { key = _fixture.KeyOf("KeyLockedRef") }));
        }

        [Fact]
        public async Task Reload_Cells_AddsTheOwnerRankColumnAnOlderDatabaseLacks()
        {
            Execute("ALTER TABLE placed_objects DROP COLUMN owner_rank");

            await Reload("cells");

            Assert.Equal((long)LoadedFixtureDatabase.RefOwnerRank, Scalar<long>("SELECT owner_rank FROM placed_objects WHERE form_key = @key", new { key = _fixture.KeyOf("RankedRef") }));
        }

        [Fact]
        public async Task Reload_Containers_AddsTheTakeAllSoundAndFilterListColumnsAnOlderDatabaseLacks()
        {
            Execute("ALTER TABLE containers DROP COLUMN take_all_sound");
            Execute("ALTER TABLE containers DROP COLUMN filter_list");

            await Reload("containers");

            Assert.Equal(_fixture.KeyOf("ContainerFilterList"), Scalar<string>("SELECT filter_list FROM containers WHERE form_key = @key", new { key = _fixture.KeyOf("ExtrasContainer") }));
        }

        [Fact]
        public async Task Reload_LeveledItems_AddsTheChanceNoneGlobalAndMaxCountColumnsAnOlderDatabaseLacks()
        {
            var before = Dump("SELECT form_key, chance_none_global, max_count, entries FROM leveled_items ORDER BY form_key");
            Execute("ALTER TABLE leveled_items DROP COLUMN chance_none_global");
            Execute("ALTER TABLE leveled_items DROP COLUMN max_count");

            await Reload("leveled_items");

            Assert.Equal(before, Dump("SELECT form_key, chance_none_global, max_count, entries FROM leveled_items ORDER BY form_key"));
            Assert.Equal((long)LoadedFixtureDatabase.ListMaxCount, Scalar<long>("SELECT max_count FROM leveled_items WHERE form_key = @key", new { key = _fixture.KeyOf("ExtendedLeveledList") }));
        }

        [Fact]
        public async Task Reload_FailureInsideJob_RollsBackToThePreviousContents()
        {
            Execute("INSERT INTO records (form_key, record_type, editor_id, source_plugin) VALUES ('0FFFFF:Fixture.esm', 'STAT', 'Stale', 'Fixture.esm')");
            Execute("INSERT INTO statics (form_key, editor_id, model_path) VALUES ('0FFFFF:Fixture.esm', 'Stale', 'stale.nif')");
            Execute("CREATE TRIGGER reject_inserts BEFORE INSERT ON statics BEGIN SELECT RAISE(ABORT, 'rejected for the test'); END");
            long staticsBefore = Scalar<long>("SELECT COUNT(*) FROM statics");

            var error = await Assert.ThrowsAsync<SqliteException>(() => Reload("statics"));

            Assert.Contains("rejected for the test", error.Message);
            Assert.Equal(staticsBefore, Scalar<long>("SELECT COUNT(*) FROM statics"));
            Assert.Equal(1, Scalar<long>("SELECT COUNT(*) FROM records WHERE form_key = '0FFFFF:Fixture.esm'"));
        }

        [Fact]
        public async Task Reload_MissingDatabase_ThrowsNamingThePath()
        {
            string missing = Path.Combine(_directory.Path, "absent.db");

            var error = await Assert.ThrowsAsync<MissingDatabaseException>(() =>
                new ESMLoader(missing) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(_fixture.EsmPath, TableReloadPlan.Create(["statics"]), TestContext.Current.CancellationToken));

            Assert.Contains(missing, error.Message);
            Assert.False(File.Exists(missing));
        }

        [Fact]
        public async Task Reload_MaterialSwaps_RestoresSwapStubAndReturnsWithoutSynthesisWhenRootsAreMissing()
        {
            Execute("DELETE FROM material_swaps");

            await Reload("material_swaps");

            Assert.Equal("RedSwap", Scalar<string>("SELECT editor_id FROM material_swaps"));
        }

        [Fact]
        public async Task Reload_RacesArmorsWeaponsAndArmorAddons_RestoresTheSelfAnimationTables()
        {
            var before = new[] { "race_subgraphs ORDER BY race, ordinal", "armor_addon_links ORDER BY armor, ordinal", "armor_addons ORDER BY form_key", "races ORDER BY form_key", "weapons ORDER BY form_key" }
                .ToDictionary(query => query, query => Dump($"SELECT * FROM {query}"));
            Assert.NotEmpty(before["race_subgraphs ORDER BY race, ordinal"]);
            Execute("DELETE FROM race_subgraphs");
            Execute("DELETE FROM armor_addon_links");
            Execute("UPDATE armor_addons SET male_model = 'tampered.nif', race = NULL");
            Execute("UPDATE weapons SET fp_model_path = 'tampered.nif', equip_sound = NULL");
            Execute("UPDATE races SET behavior_graph = NULL, template_race = NULL");

            await Reload("races", "armors", "weapons", "armor_addons");

            Assert.All(before, entry => Assert.Equal(entry.Value, Dump($"SELECT * FROM {entry.Key}")));
        }

        [Fact]
        public void ReloadPlan_ForRaces_IncludesTheSubgraphTable()
        {
            Assert.Contains("race_subgraphs", TableReloadPlan.Create(["races"]).Tables);
            Assert.Contains("armor_addon_links", TableReloadPlan.Create(["armors"]).Tables);
            Assert.Contains("RACE", TableReloadPlan.Create(["race_subgraphs"]).RecordTypes);
        }
    }
}
