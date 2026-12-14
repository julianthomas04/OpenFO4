using Dapper;
using Microsoft.Data.Sqlite;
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

    /// <summary>The next ids of the three quest tables that number their own rows; read once so a processor continues after what is there.</summary>
    internal sealed class QuestRowIds
    {
        private long _logEntry;
        private long _target;
        private long _alias;

        public long NextLogEntry() => ++_logEntry;

        public long NextTarget() => ++_target;

        public long NextAlias() => ++_alias;

        public static async Task<QuestRowIds> ReadAsync(SqliteConnection conn, SqliteTransaction transaction) => new()
        {
            _logEntry = await MaxIdAsync(conn, transaction, "quest_log_entries"),
            _target = await MaxIdAsync(conn, transaction, "quest_objective_targets"),
            _alias = await MaxIdAsync(conn, transaction, "quest_aliases"),
        };

        private static async Task<long> MaxIdAsync(SqliteConnection conn, SqliteTransaction transaction, string table) =>
            await conn.ExecuteScalarAsync<long>($"SELECT COALESCE(MAX(id), 0) FROM {table}", transaction: transaction);
    }

    internal sealed class SceneProcessor : BaseRecordProcessor<ISceneGetter>
    {
        protected override Task ProcessSpecificRecordAsync(ISceneGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction) =>
            conn.ExecuteAsync(
                "INSERT OR REPLACE INTO scenes (form_key, editor_id, quest) VALUES (@FormKey, @EditorId, @Quest)",
                new { FormKey = formKey, EditorId = record.EditorID, Quest = LinkKey.Text(record.Quest) }, transaction);
    }

    internal sealed class QuestProcessor : BaseRecordProcessor<IQuestGetter>
    {
        private QuestRowIds? _ids;

        protected override async Task ProcessSpecificRecordAsync(IQuestGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            _ids ??= await QuestRowIds.ReadAsync(conn, transaction);
            string subject = $"QUST {formKey} ({record.EditorID})";
            var data = record.Data
                ?? throw new UnsupportedEsmDataException($"{subject}: the record has no DNAM, so it has no priority, type and flags.");

            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO quests (form_key, editor_id, name, priority, quest_type, flags, event)
                  VALUES (@FormKey, @EditorId, @Name, @Priority, @QuestType, @Flags, @Event)",
                new
                {
                    FormKey = formKey,
                    EditorId = record.EditorID,
                    Name = NullWhenBlank(record.Name?.String),
                    Priority = (int)data.Priority,
                    QuestType = data.Type.ToString(),
                    Flags = (int)data.Flags,
                    Event = record.Event?.Type,
                }, transaction);

            await InsertTextGlobalsAsync(record, formKey, subject, conn, transaction);
            await InsertStagesAsync(record, formKey, subject, conn, transaction);
            await InsertObjectivesAsync(record, formKey, subject, conn, transaction);
            await InsertAliasesAsync(record, formKey, subject, conn, transaction);
            await ConditionTable.InsertAsync(conn, transaction, "quest_dialogue_conditions", "quest", formKey, record.DialogConditions, subject);
            await ConditionTable.InsertAsync(conn, transaction, "quest_event_conditions", "quest", formKey, record.UnusedConditions, subject);
        }

        private static Task<int> InsertTextGlobalsAsync(IQuestGetter record, string formKey, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            var rows = record.TextDisplayGlobals.Select((global, ord) => new
            {
                Quest = formKey,
                Ord = ord,
                Global = LinkKey.Text(global) ?? throw new UnsupportedEsmDataException($"{subject}: text global {ord} is a null link."),
            }).ToList();
            return conn.ExecuteAsync("INSERT OR REPLACE INTO quest_text_globals (quest, ord, global) VALUES (@Quest, @Ord, @Global)", rows, transaction);
        }

        private async Task InsertStagesAsync(IQuestGetter record, string formKey, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            RequireDistinct(record.Stages.Select(stage => (int)stage.Index), subject, "stage");
            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO quest_stages (quest, stage, flags) VALUES (@Quest, @Stage, @Flags)",
                record.Stages.Select(stage => new { Quest = formKey, Stage = (int)stage.Index, Flags = (int)stage.Flags }).ToList(), transaction);

            foreach (var stage in record.Stages)
            {
                foreach (var (entry, index) in stage.LogEntries.Select((logEntry, position) => (logEntry, position)))
                {
                    long id = _ids!.NextLogEntry();
                    await conn.ExecuteAsync(
                        @"INSERT OR REPLACE INTO quest_log_entries (id, quest, stage, entry_index, flags, text, next_quest)
                          VALUES (@Id, @Quest, @Stage, @EntryIndex, @Flags, @Text, @NextQuest)",
                        new
                        {
                            Id = id,
                            Quest = formKey,
                            Stage = (int)stage.Index,
                            EntryIndex = index,
                            Flags = (int)(entry.Flags ?? 0),
                            Text = NullWhenBlank(entry.Entry?.String),
                            NextQuest = LinkKey.Text(entry.NextQuest),
                        }, transaction);
                    await ConditionTable.InsertAsync(conn, transaction, "quest_log_entry_conditions", "entry", id, entry.Conditions,
                        $"{subject} stage {stage.Index} entry {index}");
                }
            }
        }

        private async Task InsertObjectivesAsync(IQuestGetter record, string formKey, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            RequireDistinct(record.Objectives.Select(objective => (int)objective.Index), subject, "objective");
            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO quest_objectives (quest, objective, flags, text) VALUES (@Quest, @Objective, @Flags, @Text)",
                record.Objectives.Select(objective => new
                {
                    Quest = formKey,
                    Objective = (int)objective.Index,
                    Flags = (int)(objective.Flags ?? 0),
                    Text = NullWhenBlank(objective.DisplayText?.String),
                }).ToList(), transaction);

            foreach (var objective in record.Objectives)
            {
                foreach (var (target, ord) in objective.Targets.Select((candidate, position) => (candidate, position)))
                {
                    long id = _ids!.NextTarget();
                    await conn.ExecuteAsync(
                        @"INSERT OR REPLACE INTO quest_objective_targets (id, quest, objective, ord, alias, flags, keyword)
                          VALUES (@Id, @Quest, @Objective, @Ord, @Alias, @Flags, @Keyword)",
                        new
                        {
                            Id = id,
                            Quest = formKey,
                            Objective = (int)objective.Index,
                            Ord = ord,
                            Alias = target.AliasID,
                            Flags = (int)target.Flags,
                            Keyword = LinkKey.Text(target.Keyword),
                        }, transaction);
                    await ConditionTable.InsertAsync(conn, transaction, "quest_objective_target_conditions", "target", id, target.Conditions,
                        $"{subject} objective {objective.Index} target {ord}");
                }
            }
        }

        private async Task InsertAliasesAsync(IQuestGetter record, string formKey, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            var aliases = QuestAliases.Rows(record.Aliases, subject);
            RequireDistinct(aliases.Select(alias => alias.AliasId), subject, "alias");

            foreach (var (alias, ord) in aliases.Select((candidate, position) => (candidate, position)))
            {
                long id = _ids!.NextAlias();
                var fill = alias.Fill;
                await conn.ExecuteAsync(
                    @"INSERT OR REPLACE INTO quest_aliases
                        (id, quest, alias_id, ord, kind, name, flags, fill_type, forced_ref, unique_actor, specific_location, location_alias, location_keyword,
                         ref_type, near_alias, near_type, event, event_data, external_quest, external_alias, create_object, create_alias, create_mode,
                         create_level, closest_to_alias, force_into_alias, display_name, max_initial_fill)
                      VALUES
                        (@Id, @Quest, @AliasId, @Ord, @Kind, @Name, @Flags, @FillType, @ForcedRef, @UniqueActor, @SpecificLocation, @LocationAlias, @LocationKeyword,
                         @RefType, @NearAlias, @NearType, @Event, @EventData, @ExternalQuest, @ExternalAlias, @CreateObject, @CreateAlias, @CreateMode,
                         @CreateLevel, @ClosestToAlias, @ForceIntoAlias, @DisplayName, @MaxInitialFill)",
                    new
                    {
                        Id = id,
                        Quest = formKey,
                        alias.AliasId,
                        Ord = ord,
                        alias.Kind,
                        alias.Name,
                        alias.Flags,
                        FillType = fill.Type,
                        fill.ForcedRef,
                        fill.UniqueActor,
                        fill.SpecificLocation,
                        fill.LocationAlias,
                        fill.LocationKeyword,
                        fill.RefType,
                        fill.NearAlias,
                        fill.NearType,
                        fill.Event,
                        fill.EventData,
                        fill.ExternalQuest,
                        fill.ExternalAlias,
                        fill.CreateObject,
                        fill.CreateAlias,
                        fill.CreateMode,
                        fill.CreateLevel,
                        alias.ClosestToAlias,
                        alias.ForceIntoAlias,
                        alias.DisplayName,
                        alias.MaxInitialFill,
                    }, transaction);

                await conn.ExecuteAsync(
                    "INSERT OR REPLACE INTO quest_alias_forms (alias_row, kind, ord, form, count) VALUES (@AliasRow, @Kind, @Ord, @Form, @Count)",
                    alias.Forms.Select(form => new { AliasRow = id, form.Kind, form.Ord, form.Form, form.Count }).ToList(), transaction);
                await conn.ExecuteAsync(
                    "INSERT OR REPLACE INTO quest_alias_linked_aliases (alias_row, ord, keyword, linked_alias) VALUES (@AliasRow, @Ord, @Keyword, @LinkedAlias)",
                    alias.LinkedAliases.Select(link => new { AliasRow = id, link.Ord, link.Keyword, link.LinkedAlias }).ToList(), transaction);
                await ConditionTable.InsertAsync(conn, transaction, "quest_alias_conditions", "alias_row", id, alias.Conditions,
                    $"{subject} alias {alias.AliasId}");
            }
        }

        private static void RequireDistinct(IEnumerable<int> ids, string subject, string what)
        {
            var repeated = ids.GroupBy(id => id).FirstOrDefault(group => group.Count() > 1);
            if (repeated is not null)
                throw new UnsupportedEsmDataException($"{subject}: the {what} id {repeated.Key} appears {repeated.Count()} times, and the database keys a {what} by its id.");
        }
    }
}
