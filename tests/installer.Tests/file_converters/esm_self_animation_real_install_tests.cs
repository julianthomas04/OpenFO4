using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins.Cache;
using Xunit;

namespace InstallerTests
{
    /// <summary>
    /// Checks the self-animation data against the Fallout4.esm of the install named by <c>OPENFO4_FO4_PATH</c>, reading the plugin directly
    /// (no conversion run). Explicit: run with <c>-- xUnit.Explicit=only</c>; it never runs in the regular suite.
    /// </summary>
    public sealed class EsmSelfAnimationRealInstallTests : IDisposable
    {
        const string PistolEditorId = "10mm";
        const string PlayerRaceEditorId = "HumanRace";

        readonly IFallout4ModDisposableGetter _file;

        public EsmSelfAnimationRealInstallTests()
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");
            _file = Fallout4Mod.CreateFromBinaryOverlay(Path.Combine(game!, "Data", "Fallout4.esm"), Fallout4Release.Fallout4);
        }

        public void Dispose() => _file.Dispose();

        [Fact(Explicit = true)]
        public void The10mmPistolHasEquipSounds()
        {
            var pistol = _file.Weapons.Single(weapon => weapon.EditorID == PistolEditorId);

            Assert.False(pistol.EquipSound.IsNull);
            Assert.False(pistol.UnequipSound.IsNull);
        }

        // Assembled guns such as the 10mm pistol take their first-person parts from their mods; only some base records name a model.
        [Fact(Explicit = true)]
        public void SomeWeaponsNameAFirstPersonModelOnTheBaseRecord()
        {
            Assert.Contains(_file.Weapons, weapon => !string.IsNullOrWhiteSpace(weapon.FirstPersonModel?.File));
        }

        [Fact(Explicit = true)]
        public void ThePlayerRacesSubgraphTemplateRaceHasAFirstPersonPipboySubgraphWithAGraphAndAnimationPaths()
        {
            var cache = _file.ToImmutableLinkCache();
            var player = _file.Races.Single(candidate => candidate.EditorID == PlayerRaceEditorId);
            var race = player.SubgraphTemplateRace.TryResolve(cache);
            Assert.NotNull(race);

            var pipboy = race.Subgraphs.Where(subgraph => subgraph.Role == Subgraph.SubgraphRole.Pipboy && subgraph.Perspective == Perspective.First).ToList();

            Assert.NotEmpty(pipboy);
            Assert.All(pipboy, subgraph => Assert.False(string.IsNullOrWhiteSpace(subgraph.BehaviorGraph)));
            Assert.Contains(pipboy, subgraph => subgraph.AnimationPaths.Count > 0);
        }

        // The default combination of the armor includes the mod whose AddonIndex property picks the armature entry.
        // Predicted before reading it: index 2 (Size_B, Medium Armor) for both. The data says index 1 (Size_A, Light Armor),
        // which is neither the first armature in record order (2 and 3 here) nor the middle one.
        [Theory(Explicit = true)]
        [InlineData("Armor_Metal_ArmLeft", 1)]
        [InlineData("Armor_Leather_ArmLeft", 1)]
        public void TheDefaultModsOfAnArmorWithVariantsSelectTheirAddonIndex(string editorId, int expected)
        {
            var cache = _file.ToImmutableLinkCache();
            var armor = _file.Armors.Single(candidate => candidate.EditorID == editorId);
            var template = armor.ObjectTemplates!.First(candidate => candidate.Default);

            var indices = template.Includes
                .Select(include => include.Mod.TryResolve(cache))
                .OfType<IArmorModificationGetter>()
                .SelectMany(mod => mod.Properties.OfType<IObjectModIntPropertyGetter<Armor.Property>>())
                .Where(property => property.Property == Armor.Property.AddonIndex)
                .Select(property => property.Value)
                .ToList();

            Assert.Equal(new[] { (uint)expected }, indices);
            Assert.Contains(armor.Armatures, armature => armature.AddonIndex == expected);
        }

        [Fact(Explicit = true)]
        public void TheGhoulRaceWearsTheArmorOfTheHumanRace()
        {
            var ghoul = _file.Races.Single(candidate => candidate.EditorID == "GhoulRace");

            Assert.Equal(PlayerRaceEditorId, ghoul.ArmorRace.TryResolve(_file.ToImmutableLinkCache())?.EditorID);
        }

        [Fact(Explicit = true)]
        public void SomeArmorLinksAnAddonWithFirstPersonModels()
        {
            var cache = _file.ToImmutableLinkCache();

            var armors = _file.Armors.Where(armor => armor.Armatures
                .Select(armature => armature.ArmorAddon.TryResolve(cache))
                .Any(addon => addon is not null && !string.IsNullOrWhiteSpace(addon.FirstPersonModel?.Male?.File)));

            Assert.NotEmpty(armors);
        }
    }
}
