using System.Text.Json;
using Xunit;

namespace InstallerTests
{
    // Armor object templates: the default combination names the mods that choose the armature entry (AddonIndex property).
    [Collection(FixtureEsm.Name)]
    public class EsmLoadArmorModsTests(LoadedFixtureDatabase db)
    {
        string? ArmorColumn(string column, string editorId) =>
            db.QuerySingle<string?>($"SELECT {column} FROM armors WHERE form_key = @key", new { key = db.KeyOf(editorId) });

        [Fact]
        public void DefaultMods_AreTheIncludesOfTheDefaultCombination()
        {
            Assert.Equal([db.KeyOf("ModGrip")], JsonSerializer.Deserialize<string[]>(ArmorColumn("default_mods", "TestArmorWithDefaultMods")!)!);
        }

        [Fact]
        public void ObjectTemplate_ListsEveryCombinationInRecordOrderWithTheDefaultFlag()
        {
            using var document = JsonDocument.Parse(ArmorColumn("object_template", "TestArmorWithDefaultMods")!);
            var combinations = document.RootElement.EnumerateArray().ToList();

            Assert.Equal([false, true], combinations.Select(combination => combination.GetProperty("default").GetBoolean()));
            Assert.Equal(db.KeyOf("ModGrip"), combinations[1].GetProperty("includes")[0].GetProperty("mod").GetString());
        }

        [Fact]
        public void ArmorWithoutObjectTemplates_HasNullTemplateColumns()
        {
            Assert.Null(ArmorColumn("default_mods", "PlainArmor"));
            Assert.Null(ArmorColumn("object_template", "PlainArmor"));
        }
    }
}
