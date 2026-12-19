using AssetConverter;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Xunit;

namespace InstallerTests
{
    // The JSON elements of the container and leveled list tables. Built from in-memory records: Mutagen resolves a COED owner
    // through the record locator of the plugin file, which a binary overlay of a synthetic plugin cannot provide.
    public class EsmInventoryEntriesTests
    {
        static readonly FormKey Item = FormKey.Factory("000A01:Test.esm");
        static readonly FormKey Npc = FormKey.Factory("000B01:Test.esm");
        static readonly FormKey Faction = FormKey.Factory("000B02:Test.esm");
        static readonly FormKey Global = FormKey.Factory("000C01:Test.esm");

        static ContainerEntry Entry(ExtraData? data)
        {
            var entry = new ContainerEntry { Item = new ContainerItem { Count = 4 }, Data = data };
            entry.Item.Item.FormKey = Item;
            return entry;
        }

        [Fact]
        public void ContainerEntry_WithoutExtraData_HasOnlyItemAndCount()
        {
            var json = ContainerEntryJson.Of(Entry(null));

            Assert.Equal((Item.ToString(), 4), (json.Item, json.Count));
            Assert.Null(json.Owner);
            Assert.Null(json.OwnerGlobal);
            Assert.Null(json.OwnerRank);
            Assert.Null(json.Condition);
        }

        [Fact]
        public void ContainerEntry_OwnedByNpc_CarriesTheNpcItsGlobalAndTheCondition()
        {
            var owner = new NpcOwner();
            owner.Npc.FormKey = Npc;
            owner.Global.FormKey = Global;

            var json = ContainerEntryJson.Of(Entry(new ExtraData { Owner = owner, ItemCondition = 0.5f }));

            Assert.Equal((Npc.ToString(), Global.ToString(), 0.5f), (json.Owner, json.OwnerGlobal, json.Condition));
            Assert.Null(json.OwnerRank);
        }

        [Fact]
        public void ContainerEntry_OwnedByNpcWithoutGlobal_LeavesTheGlobalNull()
        {
            var owner = new NpcOwner();
            owner.Npc.FormKey = Npc;

            var json = ContainerEntryJson.Of(Entry(new ExtraData { Owner = owner }));

            Assert.Equal(Npc.ToString(), json.Owner);
            Assert.Null(json.OwnerGlobal);
        }

        [Fact]
        public void ContainerEntry_OwnedByFaction_CarriesTheFactionAndTheRequiredRank()
        {
            var owner = new FactionOwner { RequiredRank = 2 };
            owner.Faction.FormKey = Faction;

            var json = ContainerEntryJson.Of(Entry(new ExtraData { Owner = owner, ItemCondition = 1f }));

            Assert.Equal((Faction.ToString(), 2), (json.Owner, json.OwnerRank));
            Assert.Null(json.OwnerGlobal);
        }

        [Fact]
        public void ContainerEntry_WithNoOwnerTarget_CarriesOnlyTheCondition()
        {
            var json = ContainerEntryJson.Of(Entry(new ExtraData { Owner = new NoOwner(), ItemCondition = 0.25f }));

            Assert.Null(json.Owner);
            Assert.Equal(0.25f, json.Condition);
        }
    }
}
