using Xunit;

namespace InstallerTests
{
    // Item rows the engine reads: the shared items table, the misc component list and the NPC faction list.
    [Collection(FixtureEsm.Name)]
    public class EsmLoadItemTests(LoadedFixtureDatabase db)
    {
        sealed class SoundRow
        {
            public string? PickupSound { get; init; }
            public string? DropSound { get; init; }
        }

        sealed class ComponentRow
        {
            public required string Component { get; init; }
            public long Count { get; init; }
        }

        sealed class FactionRow
        {
            public required string Faction { get; init; }
            public long Rank { get; init; }
        }

        long IsMarker(string editorId) =>
            db.QuerySingle<long>("SELECT is_marker FROM items WHERE form_key = @key", new { key = db.KeyOf(editorId) });

        SoundRow Sounds(string editorId) =>
            db.QuerySingle<SoundRow>("SELECT pickup_sound, drop_sound FROM items WHERE form_key = @key", new { key = db.KeyOf(editorId) });

        IReadOnlyList<ComponentRow> Components(string editorId) =>
            db.Query<ComponentRow>("SELECT component, count FROM misc_components WHERE form_key = @key ORDER BY rowid", new { key = db.KeyOf(editorId) });

        IReadOnlyList<FactionRow> Factions(string editorId) =>
            db.Query<FactionRow>("SELECT faction, rank FROM npc_factions WHERE npc = @key ORDER BY rowid", new { key = db.KeyOf(editorId) });

        [Theory]
        [InlineData("MarkerMisc", 1)]
        [InlineData("SlashedMarkerMisc", 1)]
        [InlineData("MeshesPrefixedMarkerMisc", 1)]
        [InlineData("MarkerWeapon", 1)]
        [InlineData("MarkerArmor", 1)]
        [InlineData("PlainMisc", 0)]
        [InlineData("NestedMarkersMisc", 0)]
        [InlineData("ModellessMisc", 0)]
        [InlineData("TestGrenade", 0)]
        [InlineData("PlainArmor", 0)]
        public void Item_IsMarkerOnlyWhenItsModelStartsInTheMarkersFolder(string editorId, long expected) =>
            Assert.Equal(expected, IsMarker(editorId));

        [Fact]
        public void Armor_StoresItsPickUpAndPutDownSounds()
        {
            var row = Sounds("SoundArmor");

            Assert.Equal(db.KeyOf("ItemPickupSound"), row.PickupSound);
            Assert.Equal(db.KeyOf("ItemPutDownSound"), row.DropSound);
        }

        [Fact]
        public void Armor_WithoutSounds_LeavesThemNull()
        {
            var row = Sounds("SilentArmor");

            Assert.Null(row.PickupSound);
            Assert.Null(row.DropSound);
        }

        [Fact]
        public void MiscItem_WithComponents_StoresOneRowPerComponentInRecordOrder()
        {
            var rows = Components("ComponentMisc");

            Assert.Equal(
                [(db.KeyOf("ScrapComponent"), (long)LoadedFixtureDatabase.ComponentCount), (db.KeyOf("WireComponent"), (long)LoadedFixtureDatabase.SecondComponentCount)],
                rows.Select(row => (row.Component, row.Count)));
        }

        [Fact]
        public void MiscItem_WithoutComponents_HasNoComponentRows() =>
            Assert.Empty(Components("PlainMisc"));

        [Fact]
        public void Npc_WithFactions_StoresOneRowPerMembershipWithItsRank()
        {
            var rows = Factions("OwnerNpc");

            Assert.Equal(
                [(db.KeyOf("OwnerFaction"), (long)LoadedFixtureDatabase.OwnerFactionRank), (db.KeyOf("SecondFaction"), (long)LoadedFixtureDatabase.SecondFactionRank)],
                rows.Select(row => (row.Faction, row.Rank)));
        }

        long ChanceNone(string editorId) =>
            db.QuerySingle<long>("SELECT chance_none FROM leveled_items WHERE form_key = @key", new { key = db.KeyOf(editorId) });

        [Fact]
        public void LeveledItem_StoresItsListLevelChanceNone()
        {
            Assert.Equal((long)LoadedFixtureDatabase.LeveledListChanceNone, ChanceNone("ChanceLeveledList"));
            Assert.Equal(0, ChanceNone("FixtureLeveledList"));
        }

        sealed class LeveledListRow
        {
            public string? ChanceNoneGlobal { get; init; }
            public long? MaxCount { get; init; }
            public string? Entries { get; init; }
        }

        LeveledListRow LeveledList(string editorId) =>
            db.QuerySingle<LeveledListRow>("SELECT chance_none_global AS ChanceNoneGlobal, max_count AS MaxCount, entries AS Entries FROM leveled_items WHERE form_key = @key",
                new { key = db.KeyOf(editorId) });

        [Fact]
        public void LeveledItem_StoresItsChanceNoneGlobalAndMaxCount()
        {
            var row = LeveledList("ExtendedLeveledList");

            Assert.Equal(db.KeyOf("ChanceNoneGlobal"), row.ChanceNoneGlobal);
            Assert.Equal((long)LoadedFixtureDatabase.ListMaxCount, row.MaxCount);
        }

        [Fact]
        public void LeveledItem_WithoutGlobalAndMaxCount_LeavesThemNull()
        {
            var row = LeveledList("ChanceLeveledList");

            Assert.Null(row.ChanceNoneGlobal);
            Assert.Null(row.MaxCount);
        }

        [Fact]
        public void LeveledItem_Entries_CarryTheirChanceNoneOnlyWhenTheyHaveOne()
        {
            var entries = System.Text.Json.JsonDocument.Parse(LeveledList("ExtendedLeveledList").Entries!).RootElement.EnumerateArray().ToList();

            Assert.Equal(2, entries.Count);
            Assert.Equal(LoadedFixtureDatabase.EntryChanceNone, entries[0].GetProperty("chance_none").GetInt32());
            Assert.Equal((1, 2), (entries[0].GetProperty("level").GetInt32(), entries[0].GetProperty("count").GetInt32()));
            Assert.False(entries[1].TryGetProperty("chance_none", out _));
            Assert.Equal((5, 1), (entries[1].GetProperty("level").GetInt32(), entries[1].GetProperty("count").GetInt32()));
        }

        sealed class ContainerExtrasRow
        {
            public string? TakeAllSound { get; init; }
            public string? FilterList { get; init; }
        }

        ContainerExtrasRow ContainerExtras(string editorId) =>
            db.QuerySingle<ContainerExtrasRow>("SELECT take_all_sound AS TakeAllSound, filter_list AS FilterList FROM containers WHERE form_key = @key",
                new { key = db.KeyOf(editorId) });

        [Fact]
        public void Container_StoresItsTakeAllSoundAndFilterList()
        {
            var row = ContainerExtras("ExtrasContainer");

            Assert.Equal(db.KeyOf("ItemPickupSound"), row.TakeAllSound);
            Assert.Equal(db.KeyOf("ContainerFilterList"), row.FilterList);
        }

        [Fact]
        public void Container_WithoutThem_LeavesBothNull()
        {
            var row = ContainerExtras("BareContainer");

            Assert.Null(row.TakeAllSound);
            Assert.Null(row.FilterList);
        }

        [Fact]
        public void LeveledNpc_StoresItsListLevelChanceNone() =>
            Assert.Equal((long)LoadedFixtureDatabase.LeveledListChanceNone,
                db.QuerySingle<long>("SELECT chance_none FROM leveled_npcs WHERE form_key = @key", new { key = db.KeyOf("ChanceLeveledNpcList") }));

        [Fact]
        public void Npc_WithoutFactions_HasNoFactionRows() =>
            Assert.Empty(Factions("FactionlessNpc"));
    }
}
