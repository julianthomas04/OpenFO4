using System.Text.Json.Serialization;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    /// <summary>One element of the <c>containers.items</c> JSON: the item and stack size, plus the entry's COED extra data when it has one.</summary>
    internal sealed record ContainerEntryJson(
        [property: JsonPropertyName("item")] string Item,
        [property: JsonPropertyName("count")] int Count,
        [property: JsonPropertyName("owner")] string? Owner,
        [property: JsonPropertyName("owner_global")] string? OwnerGlobal,
        [property: JsonPropertyName("owner_rank")] int? OwnerRank,
        [property: JsonPropertyName("condition")] float? Condition)
    {
        public static ContainerEntryJson Of(IContainerEntryGetter entry)
        {
            var extra = entry.Data;
            return new ContainerEntryJson(
                entry.Item.Item.FormKey.ToString(), entry.Item.Count,
                OwnerOf(extra?.Owner), OwnerGlobalOf(extra?.Owner), OwnerRankOf(extra?.Owner), extra?.ItemCondition);
        }

        // A COED owner is an NPC (optionally gated by a global), a faction (with a required rank) or nothing.
        static string? OwnerOf(IOwnerTargetGetter? owner) => owner switch
        {
            INpcOwnerGetter npc when !npc.Npc.IsNull => npc.Npc.FormKey.ToString(),
            IFactionOwnerGetter faction when !faction.Faction.IsNull => faction.Faction.FormKey.ToString(),
            _ => null,
        };

        static string? OwnerGlobalOf(IOwnerTargetGetter? owner) =>
            owner is INpcOwnerGetter { Global.IsNull: false } npc ? npc.Global.FormKey.ToString() : null;

        static int? OwnerRankOf(IOwnerTargetGetter? owner) =>
            owner is IFactionOwnerGetter { Faction.IsNull: false } faction ? faction.RequiredRank : null;
    }

    /// <summary>One element of the <c>leveled_items.entries</c> JSON; <c>chance_none</c> is a percent and absent when the entry has none.</summary>
    internal sealed record LeveledEntryJson(
        [property: JsonPropertyName("ref")] string? Ref,
        [property: JsonPropertyName("level")] int Level,
        [property: JsonPropertyName("count")] int Count,
        [property: JsonPropertyName("chance_none")] int? ChanceNone)
    {
        public static LeveledEntryJson Of(ILeveledItemEntryGetter entry)
        {
            int percent = entry.Data == null ? 0 : (int)Math.Round(entry.Data.ChanceNone.Value * 100);
            return new LeveledEntryJson(
                entry.Data?.Reference.FormKey.ToString(), entry.Data?.Level ?? 0, entry.Data?.Count ?? 1, percent == 0 ? null : percent);
        }
    }
}
