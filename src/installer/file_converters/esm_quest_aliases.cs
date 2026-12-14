using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;

namespace AssetConverter
{
    /// <summary>The fill shape of one alias and the columns it fills. A column that does not belong to the shape stays null.</summary>
    internal sealed record QuestAliasFill(string Type)
    {
        public string? ForcedRef { get; init; }
        public string? UniqueActor { get; init; }
        public string? SpecificLocation { get; init; }
        public int? LocationAlias { get; init; }
        public string? LocationKeyword { get; init; }
        public string? RefType { get; init; }
        public int? NearAlias { get; init; }
        public int? NearType { get; init; }
        public string? Event { get; init; }
        public byte[]? EventData { get; init; }
        public string? ExternalQuest { get; init; }
        public int? ExternalAlias { get; init; }
        public string? CreateObject { get; init; }
        public int? CreateAlias { get; init; }
        public int? CreateMode { get; init; }
        public int? CreateLevel { get; init; }
    }

    internal sealed record AliasForm(string Kind, int Ord, string Form, int? Count);

    internal sealed record LinkedAliasRow(int Ord, string? Keyword, int LinkedAlias);

    internal sealed record QuestAliasRow(
        int AliasId, string Kind, string? Name, int? Flags, QuestAliasFill Fill, int? ClosestToAlias, int? ForceIntoAlias, string? DisplayName,
        int? MaxInitialFill, IReadOnlyList<AliasForm> Forms, IReadOnlyList<LinkedAliasRow> LinkedAliases, IReadOnlyList<IConditionGetter> Conditions);

    /// <summary>Reads the aliases of a quest into rows: which one fill shape each carries, and the forms and links it hands out.</summary>
    internal static class QuestAliases
    {
        public const string ReferenceKind = "reference";
        public const string LocationKind = "location";
        public const string CollectionKind = "collection";

        public static IReadOnlyList<QuestAliasRow> Rows(IReadOnlyList<IAQuestAliasGetter>? aliases, string subject)
        {
            var rows = new List<QuestAliasRow>();
            var collections = new List<ICollectionAliasGetter>();
            foreach (var alias in aliases ?? [])
            {
                switch (alias)
                {
                    case IQuestReferenceAliasGetter reference:
                        rows.Add(Reference(reference, $"{subject} alias {reference.ID}"));
                        break;
                    case IQuestLocationAliasGetter location:
                        rows.Add(Location(location, $"{subject} alias {location.ID}"));
                        break;
                    case IQuestCollectionAliasGetter collection:
                        collections.AddRange(collection.Collection);
                        break;
                    default:
                        throw new UnsupportedEsmDataException($"{subject}: an alias of type {alias.GetType().Name} is not a reference, location or collection alias.");
                }
            }
            foreach (var marker in collections)
                MarkCollection(rows, marker, subject);
            return rows;
        }

        /// <summary>
        /// The data lists a collection alias after the reference alias blocks, as an id and a fill count. The id is that of a reference
        /// alias of the same quest, which is the collection: its block carries the fill, so the two become one row.
        /// Mutagen's overlay hands every marker list entry the rest of the quest's markers too, so the same marker arrives more than
        /// once; a repeat with the same count is that, and a repeat with another count is a conflict.
        /// </summary>
        private static void MarkCollection(List<QuestAliasRow> rows, ICollectionAliasGetter marker, string subject)
        {
            int index = rows.FindIndex(row => row.AliasId == marker.AliasID);
            if (index < 0 || rows[index].Kind == LocationKind)
                throw new UnsupportedEsmDataException($"{subject}: the collection marker for alias {marker.AliasID} names no reference alias of the quest.");
            if (rows[index].Kind == CollectionKind)
            {
                if (rows[index].MaxInitialFill != marker.MaxInitialFillCount)
                    throw new UnsupportedEsmDataException($"{subject}: alias {marker.AliasID} has collection markers with the fill counts {rows[index].MaxInitialFill} and {marker.MaxInitialFillCount}.");
                return;
            }
            rows[index] = rows[index] with { Kind = CollectionKind, MaxInitialFill = marker.MaxInitialFillCount };
        }

        private static QuestAliasRow Reference(IQuestReferenceAliasGetter alias, string subject)
        {
            var shapes = new List<QuestAliasFill>();
            if (!alias.ForcedReference.IsNull)
                shapes.Add(new("forced") { ForcedRef = LinkKey.Text(alias.ForcedReference) });
            if (!alias.UniqueActor.IsNull)
                shapes.Add(new("unique_actor") { UniqueActor = LinkKey.Text(alias.UniqueActor) });
            if (alias.Location is { } inLocation)
                shapes.Add(new("location_alias_ref")
                {
                    LocationAlias = inLocation.AliasID,
                    LocationKeyword = LinkKey.Text(inLocation.Keyword),
                    RefType = LinkKey.Text(inLocation.RefType),
                });
            if (alias.External is { } external)
                shapes.Add(new("external") { ExternalQuest = LinkKey.Text(external.Quest), ExternalAlias = external.AliasID });
            if (alias.CreateReferenceToObject is { } create)
                shapes.Add(new("create")
                {
                    CreateObject = LinkKey.Text(create.Object),
                    CreateAlias = create.AliasID,
                    CreateMode = (int)create.Create,
                    CreateLevel = (int)create.Level,
                });
            if (alias.FindMatchingRefNearAlias is { } near)
                shapes.Add(new("near_alias") { NearAlias = near.AliasID, NearType = (int?)near.Type });
            if (alias.FindMatchingRefFromEvent is { } fromEvent)
                shapes.Add(FromEvent(fromEvent));

            return new QuestAliasRow(
                (int)alias.ID, ReferenceKind, NullWhenEmpty(alias.Name), (int)(alias.Flags ?? 0), OneShape(shapes, alias.Conditions.Count, subject),
                alias.ClosestToAlias, alias.AliasIDToForceIntoWhenFilled, LinkKey.Text(alias.DisplayName), MaxInitialFill: null,
                Forms(alias, subject), LinkedAliases(alias.LinkedAliases), alias.Conditions);
        }

        private static QuestAliasRow Location(IQuestLocationAliasGetter alias, string subject)
        {
            var shapes = new List<QuestAliasFill>();
            if (!alias.SpecificLocation.IsNull)
                shapes.Add(new("specific_location") { SpecificLocation = LinkKey.Text(alias.SpecificLocation) });
            if (alias.ReferenceAliasLocation is { } ofReference)
                shapes.Add(new("alias_location") { LocationAlias = ofReference.AliasID, LocationKeyword = LinkKey.Text(ofReference.Keyword) });
            if (alias.ExternalAliasLocation is { } external)
                shapes.Add(new("external") { ExternalQuest = LinkKey.Text(external.Quest), ExternalAlias = external.AliasID });
            if (alias.FindMatchingRefFromEvent is { } fromEvent)
                shapes.Add(FromEvent(fromEvent));

            return new QuestAliasRow(
                (int)alias.ID, LocationKind, NullWhenEmpty(alias.Name), (int)(alias.Flags ?? 0), OneShape(shapes, alias.Conditions.Count, subject),
                alias.ClosestToAlias, alias.AliasIDToForceIntoWhenFilled, DisplayName: null, MaxInitialFill: null,
                [], [], alias.Conditions);
        }

        private static QuestAliasFill FromEvent(IFindMatchingRefFromEventGetter fromEvent) => new("from_event")
        {
            Event = fromEvent.FromEvent?.Type,
            EventData = fromEvent.EventData is { } payload ? payload.Span.ToArray() : null,
        };

        /// <summary>Fill conditions come with every shape; with no shape they are the fill, and with neither the alias is not filled by data.</summary>
        private static QuestAliasFill OneShape(IReadOnlyList<QuestAliasFill> shapes, int conditionCount, string subject) => shapes.Count switch
        {
            0 => new QuestAliasFill(conditionCount > 0 ? "conditions" : "none"),
            1 => shapes[0],
            _ => throw new UnsupportedEsmDataException($"{subject}: the alias carries {shapes.Count} fill shapes ({string.Join(", ", shapes.Select(shape => shape.Type))}), and the database stores one."),
        };

        private static List<AliasForm> Forms(IQuestReferenceAliasGetter alias, string subject)
        {
            var forms = new List<AliasForm>();
            forms.AddRange(Listed("package", alias.PackageData, subject));
            forms.AddRange(Listed("faction", alias.Factions, subject));
            forms.AddRange(Listed("keyword", alias.Keywords, subject));
            forms.AddRange(Listed("spell", alias.Spells, subject));
            forms.AddRange(Items(alias.Items, subject));
            forms.AddRange(OneLink("voice_type", alias.VoiceTypes));
            forms.AddRange(OneLink("forced_voice", alias.ForcedVoice));
            forms.AddRange(OneLink("death_item", alias.DeathItem));
            forms.AddRange(OneLink("spectator_override_list", alias.SpectatorOverridePackageList));
            forms.AddRange(OneLink("observe_dead_body_override_list", alias.ObserveDeadBodyOverridePackageList));
            forms.AddRange(OneLink("guard_warn_override_list", alias.GuardWarnOverridePackageList));
            forms.AddRange(OneLink("combat_override_list", alias.CombatOverridePackageList));
            return forms;
        }

        private static IEnumerable<AliasForm> Listed(string kind, IEnumerable<IFormLinkGetter>? links, string subject) =>
            (links ?? []).Select((link, ord) => new AliasForm(kind, ord, LinkKey.Text(link)
                ?? throw new UnsupportedEsmDataException($"{subject}: {kind} {ord} is a null link."), null));

        private static IEnumerable<AliasForm> OneLink(string kind, IFormLinkGetter link) =>
            link.IsNull ? [] : [new AliasForm(kind, 0, link.FormKey.ToString(), null)];

        private static IEnumerable<AliasForm> Items(IReadOnlyList<IContainerEntryGetter>? items, string subject) =>
            (items ?? []).Select((entry, ord) =>
            {
                if (entry.Data is not null)
                    throw new UnsupportedEsmDataException($"{subject}: item {ord} carries extra data, which the database does not store.");
                return new AliasForm("item", ord, LinkKey.Text(entry.Item.Item)
                    ?? throw new UnsupportedEsmDataException($"{subject}: item {ord} is a null link."), entry.Item.Count);
            });

        private static List<LinkedAliasRow> LinkedAliases(IReadOnlyList<ILinkedAliasGetter>? links) =>
            (links ?? []).Select((link, ord) => new LinkedAliasRow(ord, LinkKey.Text(link.Keyword), link.AliasID)).ToList();

        private static string? NullWhenEmpty(string? text) => string.IsNullOrEmpty(text) ? null : text;
    }
}
