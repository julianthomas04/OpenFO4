using System.Text.Json;
using Xunit;

namespace InstallerTests
{
    // Race subgraphs, armor addons with their ARMO links and the first-person weapon data the self-animation reads.
    [Collection(FixtureEsm.Name)]
    public class EsmLoadSelfAnimationTests(LoadedFixtureDatabase db)
    {
        sealed class SubgraphRow
        {
            public long Ordinal { get; init; }
            public string? Role { get; init; }
            public string? Perspective { get; init; }
            public string? BehaviorGraph { get; init; }
            public string? ActorKeywords { get; init; }
            public string? TargetKeywords { get; init; }
            public string? AnimPaths { get; init; }
        }

        sealed class RaceRow
        {
            public string? TemplateRace { get; init; }
            public string? AdditiveRace { get; init; }
            public string? BehaviorGraph { get; init; }
        }

        sealed class AddonRow
        {
            public string? Race { get; init; }
            public string? AdditionalRaces { get; init; }
            public long? BipedSlots { get; init; }
            public string? MaleModel { get; init; }
            public string? FemaleModel { get; init; }
            public string? MaleFpModel { get; init; }
            public string? FemaleFpModel { get; init; }
        }

        sealed class LinkRow
        {
            public long Ordinal { get; init; }
            public string? Addon { get; init; }
        }

        sealed class WeaponRow
        {
            public string? FpModelPath { get; init; }
            public string? EquipSound { get; init; }
            public string? UnequipSound { get; init; }
            public string? EquipFastSound { get; init; }
            public string? EquipmentType { get; init; }
        }

        static string[] Strings(string? json) => JsonSerializer.Deserialize<string[]>(json!)!;

        IReadOnlyList<SubgraphRow> Subgraphs(string raceEditorId) =>
            db.Query<SubgraphRow>("SELECT * FROM race_subgraphs WHERE race = @key ORDER BY ordinal", new { key = db.KeyOf(raceEditorId) });

        AddonRow Addon(string editorId) =>
            db.QuerySingle<AddonRow>("SELECT * FROM armor_addons WHERE form_key = @key", new { key = db.KeyOf(editorId) });

        [Fact]
        public void Race_StoresTheSubgraphTemplateAndAdditiveRaces()
        {
            var row = db.QuerySingle<RaceRow>("SELECT * FROM races WHERE form_key = @key", new { key = db.KeyOf("SubgraphRace") });

            Assert.Equal(db.KeyOf("TemplateRace"), row.TemplateRace);
            Assert.Equal(db.KeyOf("AdditiveRace"), row.AdditiveRace);
        }

        [Fact]
        public void Race_BehaviorGraph_IsAJsonObjectOfTheMaleAndFemaleGraphPaths()
        {
            var json = db.QuerySingle<RaceRow>("SELECT * FROM races WHERE form_key = @key", new { key = db.KeyOf("SubgraphRace") }).BehaviorGraph;

            using var document = JsonDocument.Parse(json!);
            Assert.Equal(SelfAnimationFixture.BehaviorGraphPath, document.RootElement.GetProperty("male").GetString());
            Assert.Equal(SelfAnimationFixture.FemaleBehaviorGraphPath, document.RootElement.GetProperty("female").GetString());
        }

        [Fact]
        public void RaceWithoutSubgraphData_HasNullSubgraphColumnsAndNoSubgraphRows()
        {
            var row = db.QuerySingle<RaceRow>("SELECT * FROM races WHERE form_key = @key", new { key = db.KeyOf("PlainRace") });

            Assert.Null(row.TemplateRace);
            Assert.Null(row.AdditiveRace);
            Assert.Null(row.BehaviorGraph);
            Assert.Empty(Subgraphs("PlainRace"));
        }

        [Fact]
        public void RaceSubgraphs_AreStoredInRecordOrderWithRolePerspectiveAndGraph()
        {
            var rows = Subgraphs("SubgraphRace");

            Assert.Equal([(0L, "Pipboy", "First", SelfAnimationFixture.PipboyGraphPath), (1L, "Weapon", "Third", SelfAnimationFixture.WeaponGraphPath)],
                rows.Select(row => (row.Ordinal, row.Role, row.Perspective, row.BehaviorGraph)));
        }

        [Fact]
        public void RaceSubgraph_StoresKeywordsAsFormKeysAndAnimationPathsVerbatim()
        {
            var pipboy = Subgraphs("SubgraphRace")[0];
            var weapon = Subgraphs("SubgraphRace")[1];

            Assert.Equal([db.KeyOf("ActorKeyword")], Strings(pipboy.ActorKeywords));
            Assert.Equal([SelfAnimationFixture.PipboyAnimationPath], Strings(pipboy.AnimPaths));
            Assert.Equal([db.KeyOf("TargetKeyword"), db.KeyOf("ActorKeyword")], Strings(weapon.TargetKeywords));
        }

        [Fact]
        public void ArmorAddon_StoresRaceAdditionalRacesAndBipedSlots()
        {
            var row = Addon("HumanAddon");

            Assert.Equal(db.KeyOf("TemplateRace"), row.Race);
            Assert.Equal([db.KeyOf("AdditiveRace"), db.KeyOf("PlainRace")], Strings(row.AdditionalRaces));
            Assert.Equal((long?)SelfAnimationFixture.ArmorAddonSlots, row.BipedSlots);
        }

        [Fact]
        public void ArmorAddon_StoresWorldAndFirstPersonModelsPerSexLowerCase()
        {
            var row = Addon("HumanAddon");

            Assert.Equal(@"armor\test\male.nif", row.MaleModel);
            Assert.Equal(@"armor\test\female.nif", row.FemaleModel);
            Assert.Equal(@"armor\test\malefirstperson.nif", row.MaleFpModel);
            Assert.Equal(@"armor\test\femalefirstperson.nif", row.FemaleFpModel);
        }

        [Fact]
        public void ArmorAddonWithoutData_KeepsItsRowWithNullColumns()
        {
            var row = Addon("BareAddon");

            Assert.Null(row.Race);
            Assert.Null(row.MaleModel);
            Assert.Null(row.FemaleFpModel);
            Assert.Null(row.BipedSlots);
        }

        [Fact]
        public void ArmorAddonLinks_ListTheArmatureAddonsInOrderSkippingEmptyEntries()
        {
            var links = db.Query<LinkRow>("SELECT * FROM armor_addon_links WHERE armor = @key ORDER BY ordinal", new { key = db.KeyOf("AddonArmor") });

            Assert.Equal([(0L, db.KeyOf("BareAddon")), (1L, db.KeyOf("HumanAddon"))], links.Select(link => (link.Ordinal, link.Addon)));
        }

        [Fact]
        public void ArmorWithoutArmatures_HasNoLinks()
        {
            Assert.Equal(0, db.QuerySingle<long>("SELECT COUNT(*) FROM armor_addon_links WHERE armor = @key", new { key = db.KeyOf("PlainArmor") }));
        }

        [Fact]
        public void Weapon_StoresTheFirstPersonModelLowerCaseAndTheEquipSoundsAndTypeAsFormKeys()
        {
            var row = db.QuerySingle<WeaponRow>("SELECT * FROM weapons WHERE form_key = @key", new { key = db.KeyOf("FirstPersonPistol") });

            Assert.Equal(SelfAnimationFixture.FirstPersonWeaponModel.ToLowerInvariant(), row.FpModelPath);
            Assert.Equal(db.KeyOf("EquipSoundDescriptor"), row.EquipSound);
            Assert.Equal(db.KeyOf("UnequipSoundDescriptor"), row.UnequipSound);
            Assert.Equal(db.KeyOf("FastEquipSoundDescriptor"), row.EquipFastSound);
            Assert.Equal(db.KeyOf("RightHandEquip"), row.EquipmentType);
        }

        [Fact]
        public void WeaponWithoutFirstPersonData_HasNullColumns()
        {
            var row = db.QuerySingle<WeaponRow>("SELECT * FROM weapons WHERE form_key = @key", new { key = db.KeyOf("TestGrenade") });

            Assert.Null(row.FpModelPath);
            Assert.Null(row.EquipSound);
            Assert.Null(row.EquipmentType);
        }
    }
}
