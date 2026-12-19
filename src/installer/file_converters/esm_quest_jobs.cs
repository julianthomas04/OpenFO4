using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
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

    internal sealed class QuestProcessor : BaseRecordProcessor<IQuestGetter>
    {
        private QuestRowIds? _ids;

        protected override async Task ProcessSpecificRecordAsync(IQuestGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            var ids = _ids ??= await QuestRowIds.ReadAsync(conn, transaction);
            string subject = $"QUST {formKey} ({record.EditorID})";
            var data = record.Data
                ?? throw new UnsupportedEsmDataException($"{subject}: the record has no DNAM, so it has no priority, type and flags.");

            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO quests (form_key, editor_id, name, priority, quest_type, flags, event, quest_group)
                  VALUES (@FormKey, @EditorId, @Name, @Priority, @QuestType, @Flags, @Event, @QuestGroup)",
                new
                {
                    FormKey = formKey,
                    EditorId = record.EditorID,
                    Name = NullWhenBlank(record.Name?.String),
                    Priority = (int)data.Priority,
                    QuestType = data.Type.ToString(),
                    Flags = (int)data.Flags,
                    Event = record.Event?.Type,
                    QuestGroup = LinkKey.Text(record.QuestGroup),
                }, transaction);

            await InsertTextGlobalsAsync(record, formKey, subject, conn, transaction);
            await InsertStagesAsync(record, formKey, subject, ids, conn, transaction);
            await InsertObjectivesAsync(record, formKey, subject, ids, conn, transaction);
            await InsertAliasesAsync(record, formKey, subject, ids, conn, transaction);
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

        private static async Task InsertStagesAsync(IQuestGetter record, string formKey, string subject, QuestRowIds ids, SqliteConnection conn, SqliteTransaction transaction)
        {
            RequireDistinct(record.Stages.Select(stage => (int)stage.Index), subject, "stage");
            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO quest_stages (quest, stage, flags) VALUES (@Quest, @Stage, @Flags)",
                record.Stages.Select(stage => new { Quest = formKey, Stage = (int)stage.Index, Flags = (int)stage.Flags }).ToList(), transaction);

            foreach (var stage in record.Stages)
            {
                foreach (var (entry, index) in Indexed(stage.LogEntries))
                {
                    long id = ids.NextLogEntry();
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

        private static async Task InsertObjectivesAsync(IQuestGetter record, string formKey, string subject, QuestRowIds ids, SqliteConnection conn, SqliteTransaction transaction)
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
                foreach (var (target, ord) in Indexed(objective.Targets))
                {
                    long id = ids.NextTarget();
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

        private static async Task InsertAliasesAsync(IQuestGetter record, string formKey, string subject, QuestRowIds ids, SqliteConnection conn, SqliteTransaction transaction)
        {
            var aliases = QuestAliases.Rows(record.Aliases, subject);
            RequireDistinct(aliases.Select(alias => alias.AliasId), subject, "alias");

            foreach (var (alias, ord) in Indexed(aliases))
            {
                long id = ids.NextAlias();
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

        private static IEnumerable<(T Item, int Position)> Indexed<T>(IEnumerable<T> items) => items.Select((item, position) => (item, position));

        private static void RequireDistinct(IEnumerable<int> ids, string subject, string what)
        {
            var repeated = ids.GroupBy(id => id).FirstOrDefault(group => group.Count() > 1);
            if (repeated is not null)
                throw new UnsupportedEsmDataException($"{subject}: the {what} id {repeated.Key} appears {repeated.Count()} times, and the database keys a {what} by its id.");
        }
    }
}
