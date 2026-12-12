using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;

namespace InstallerTests
{
    /// <summary>Records for the first-person self-animation data: race subgraphs, armor addons and their links, weapon first-person data.</summary>
    internal static class SelfAnimationFixture
    {
        public const string BehaviorGraphPath = @"Actors\Character\Behaviors\RootBehavior.hkx";
        public const string FemaleBehaviorGraphPath = @"Actors\Character\Behaviors\FemaleRootBehavior.hkx";
        public const string PipboyGraphPath = @"Actors\Character\Behaviors\Pipboy.hkx";
        public const string PipboyAnimationPath = @"Actors\Character\Animations\Pipboy";
        public const string WeaponGraphPath = @"Actors\Character\Behaviors\GunBehavior.hkx";
        public const string FirstPersonWeaponModel = @"Weapons\Test\FirstPerson.NIF";
        public const float MaleHeight = 1.02f;
        public const float FemaleHeight = 0.98f;
        public const uint ArmorAddonSlots = (uint)(BipedObjectFlag.Body | BipedObjectFlag.LeftHand | BipedObjectFlag.RightHand);

        public static void Describe(TinyPlugin plugin)
        {
            plugin.AddKeyword("ActorKeyword");
            plugin.AddKeyword("TargetKeyword");
            plugin.AddMovementType("WalkMovement");
            plugin.AddMovementType("SneakMovement");
            plugin.AddTextureSet("MaleSkin");
            plugin.AddTextureSet("FemaleSkin");
            plugin.AddRace("TemplateRace");
            plugin.AddRace("AdditiveRace");
            plugin.AddRace("ArmorRace");
            plugin.AddRace("SubgraphRace", race =>
            {
                race.SubgraphTemplateRace.FormKey = plugin.FormKeyOf("TemplateRace");
                race.SubgraphAdditiveRace.FormKey = plugin.FormKeyOf("AdditiveRace");
                race.ArmorRace.FormKey = plugin.FormKeyOf("ArmorRace");
                race.BehaviorGraph = new GenderedItem<Model?>(new Model { File = BehaviorGraphPath }, new Model { File = FemaleBehaviorGraphPath });
                race.SkeletalModel = new GenderedItem<SimpleModel?>(new SimpleModel { File = @"Actors\Character\CharacterAssets\Skeleton.NIF" }, new SimpleModel { File = @"Actors\Character\CharacterAssets\FemaleSkeleton.NIF" });
                race.BaseMovementDefault.FormKey = plugin.FormKeyOf("WalkMovement");
                race.BaseMovementDefaultSneak.FormKey = plugin.FormKeyOf("SneakMovement");
                race.Height = new GenderedItem<float>(1.02f, 0.98f);
                race.Subgraphs.Add(PipboySubgraph(plugin));
                race.Subgraphs.Add(WeaponSubgraph(plugin));
            });
            plugin.AddRace("PlainRace");

            plugin.AddArmorAddon("HumanAddon", addon =>
            {
                addon.Race.FormKey = plugin.FormKeyOf("TemplateRace");
                addon.AdditionalRaces.Add(new FormLink<IRaceGetter>(plugin.FormKeyOf("AdditiveRace")));
                addon.AdditionalRaces.Add(new FormLink<IRaceGetter>(plugin.FormKeyOf("PlainRace")));
                addon.BodyTemplate = new BodyTemplate { FirstPersonFlags = (BipedObjectFlag)ArmorAddonSlots };
                addon.WorldModel = new GenderedItem<Model?>(new Model { File = @"Armor\Test\Male.NIF" }, new Model { File = @"Armor\Test\Female.NIF" });
                addon.Priority = new GenderedItem<byte>(30, 31);
                addon.SkinTexture = new GenderedItem<IFormLinkNullableGetter<ITextureSetGetter>>(
                    new FormLinkNullable<ITextureSetGetter>(plugin.FormKeyOf("MaleSkin")), new FormLinkNullable<ITextureSetGetter>(plugin.FormKeyOf("FemaleSkin")));
                addon.FirstPersonModel = new GenderedItem<Model?>(new Model { File = @"Armor\Test\MaleFirstPerson.NIF" }, new Model { File = @"Armor\Test\FemaleFirstPerson.NIF" });
            });
            plugin.AddArmorAddon("BareAddon");
            plugin.AddArmor("AddonArmor", armor =>
            {
                armor.Armatures.Add(new ArmorAddonModel { ArmorAddon = { FormKey = plugin.FormKeyOf("BareAddon") } });
                armor.Armatures.Add(new ArmorAddonModel { AddonIndex = 9 });
                armor.Armatures.Add(new ArmorAddonModel { AddonIndex = 4, ArmorAddon = { FormKey = plugin.FormKeyOf("HumanAddon") } });
            });

            plugin.AddEquipType("RightHandEquip");
            plugin.AddSoundDescriptor("EquipSoundDescriptor", descriptor => descriptor.Data = new SoundDescriptorStandardData());
            plugin.AddSoundDescriptor("UnequipSoundDescriptor", descriptor => descriptor.Data = new SoundDescriptorStandardData());
            plugin.AddSoundDescriptor("FastEquipSoundDescriptor", descriptor => descriptor.Data = new SoundDescriptorStandardData());
            plugin.AddWeapon("FirstPersonPistol", @"Weapons\Test\World.nif", weapon =>
            {
                weapon.FirstPersonModel = new Model { File = FirstPersonWeaponModel };
                weapon.EquipSound.FormKey = plugin.FormKeyOf("EquipSoundDescriptor");
                weapon.UnequipSound.FormKey = plugin.FormKeyOf("UnequipSoundDescriptor");
                weapon.FastEquipSound.FormKey = plugin.FormKeyOf("FastEquipSoundDescriptor");
                weapon.EquipmentType.FormKey = plugin.FormKeyOf("RightHandEquip");
            });
        }

        static Subgraph PipboySubgraph(TinyPlugin plugin)
        {
            var subgraph = new Subgraph { Role = Subgraph.SubgraphRole.Pipboy, Perspective = Perspective.First, BehaviorGraph = PipboyGraphPath };
            subgraph.ActorKeywords.Add(new FormLink<IKeywordGetter>(plugin.FormKeyOf("ActorKeyword")));
            subgraph.AnimationPaths.Add(PipboyAnimationPath);
            return subgraph;
        }

        static Subgraph WeaponSubgraph(TinyPlugin plugin)
        {
            var subgraph = new Subgraph { Role = Subgraph.SubgraphRole.Weapon, Perspective = Perspective.Third, BehaviorGraph = WeaponGraphPath };
            subgraph.ActorKeywords.Add(new FormLink<IKeywordGetter>(plugin.FormKeyOf("ActorKeyword")));
            subgraph.TargetKeywords.Add(new FormLink<IKeywordGetter>(plugin.FormKeyOf("TargetKeyword")));
            subgraph.TargetKeywords.Add(new FormLink<IKeywordGetter>(plugin.FormKeyOf("ActorKeyword")));
            return subgraph;
        }
    }
}
