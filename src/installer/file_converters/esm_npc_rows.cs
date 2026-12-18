using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;

namespace AssetConverter
{
    internal sealed record NpcTemplateRow(string Npc, int Slot, string Template);

    /// <summary>The 13 TPTA slots: which actor an NPC takes each group of its data from.</summary>
    internal static class NpcTemplateSlots
    {
        /// <summary>
        /// One row per slot whose TPTA entry names a template. Whether a slot is inherited is decided by the NPC's template flags;
        /// open question: whether an inherited slot with a null entry falls back to the TPLT template.
        /// </summary>
        public static List<NpcTemplateRow> Rows(string npc, ITemplateActorsGetter? templates)
        {
            var rows = new List<NpcTemplateRow>();
            if (templates is null) return rows;

            IFormLinkGetter<INpcSpawnGetter>[] slots =
            [
                templates.TraitTemplate, templates.StatsTemplate, templates.FactionsTemplate, templates.SpellListTemplate,
                templates.AiDataTemplate, templates.AiPackagesTemplate, templates.ModelOrAnimationTemplate, templates.BaseDataTemplate,
                templates.InventoryTemplate, templates.ScriptTemplate, templates.DefPackListTemplate, templates.AttackDataTemplate,
                templates.KeywordsTemplate,
            ];
            for (int slot = 0; slot < slots.Length; slot++)
                if (!slots[slot].IsNull)
                    rows.Add(new NpcTemplateRow(npc, slot, slots[slot].FormKey.ToString()));
            return rows;
        }
    }
}
