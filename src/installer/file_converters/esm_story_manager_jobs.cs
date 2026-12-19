using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;

namespace AssetConverter
{
    internal sealed record StoryManagerQuestRow(int Ord, string Quest, long? Flags, double? HoursUntilReset);

    internal sealed record StoryManagerNodeRow(
        string Kind, string? Parent, string? PreviousSibling, int Flags, int? QuestFlags, long? MaxConcurrentQuests, long? MaxQuestsToRun,
        double? HoursUntilReset, string? Event, IReadOnlyList<StoryManagerQuestRow> Quests);

    /// <summary>Reads a story manager node into the columns of its table; the three node records share one table, told apart by <c>kind</c>.</summary>
    internal static class StoryManagerNodes
    {
        public const string EventKind = "event";
        public const string BranchKind = "branch";
        public const string QuestKind = "quest";

        /// <summary>The parent every event node names. It is no record of the file, so the node has no parent row to point at.</summary>
        private static readonly string RootParent = FormKey.Factory("00005B:Fallout4.esm").ToString();

        public static StoryManagerNodeRow Row(IAStoryManagerNodeGetter node, string subject)
        {
            string? parent = LinkKey.Text(node.Parent);
            if (parent == RootParent)
                parent = null;
            string? previous = LinkKey.Text(node.PreviousSibling);

            return node switch
            {
                IStoryManagerEventNodeGetter eventNode => new StoryManagerNodeRow(
                    EventKind, parent, previous, (int)(eventNode.Flags ?? 0), QuestFlags: null, eventNode.MaxConcurrentQuests, MaxQuestsToRun: null,
                    HoursUntilReset: null, eventNode.Type is { } type ? new RecordType((int)type).Type : null, []),
                IStoryManagerBranchNodeGetter branchNode => new StoryManagerNodeRow(
                    BranchKind, parent, previous, (int)(branchNode.Flags ?? 0), QuestFlags: null, branchNode.MaxConcurrentQuests, MaxQuestsToRun: null,
                    HoursUntilReset: null, Event: null, []),
                IStoryManagerQuestNodeGetter questNode => new StoryManagerNodeRow(
                    QuestKind, parent, previous, (int)questNode.Flags, (int)questNode.QuestFlags, questNode.MaxConcurrentQuests, questNode.MaxNumQuestsToRun,
                    questNode.HoursUntilReset, Event: null, Quests(questNode, subject)),
                _ => throw new UnsupportedEsmDataException($"{subject}: a {node.GetType().Name} is not an event, branch or quest node."),
            };
        }

        /// <summary>
        /// Mutagen divides the RNAM float of a node's quest by 24 on read, while the HNAM float of the node itself comes through unchanged.
        /// Both columns hold the stored float, so the division is undone here.
        /// </summary>
        private const float RnamScale = 24f;

        private static List<StoryManagerQuestRow> Quests(IStoryManagerQuestNodeGetter node, string subject) =>
            node.Quests.Select((entry, ord) => new StoryManagerQuestRow(
                ord, LinkKey.Text(entry.Quest) ?? throw new UnsupportedEsmDataException($"{subject}: quest {ord} is a null link."),
                entry.FNAM, entry.HoursUntilReset * RnamScale)).ToList();
    }

    internal sealed class StoryManagerNodeProcessor : BaseRecordProcessor<IAStoryManagerNodeGetter>
    {
        protected override async Task ProcessSpecificRecordAsync(IAStoryManagerNodeGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            string subject = $"Story manager node {formKey} ({record.EditorID})";
            var row = StoryManagerNodes.Row(record, subject);

            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO story_manager_nodes
                    (form_key, editor_id, kind, parent, previous_sibling, flags, quest_flags, max_concurrent_quests, max_quests_to_run, hours_until_reset, event)
                  VALUES
                    (@FormKey, @EditorId, @Kind, @Parent, @PreviousSibling, @Flags, @QuestFlags, @MaxConcurrentQuests, @MaxQuestsToRun, @HoursUntilReset, @Event)",
                new
                {
                    FormKey = formKey,
                    EditorId = record.EditorID,
                    row.Kind,
                    row.Parent,
                    row.PreviousSibling,
                    row.Flags,
                    row.QuestFlags,
                    row.MaxConcurrentQuests,
                    row.MaxQuestsToRun,
                    row.HoursUntilReset,
                    row.Event,
                }, transaction);

            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO story_manager_node_quests (node, ord, quest, flags, hours_until_reset) VALUES (@Node, @Ord, @Quest, @Flags, @HoursUntilReset)",
                row.Quests.Select(quest => new { Node = formKey, quest.Ord, quest.Quest, quest.Flags, quest.HoursUntilReset }).ToList(), transaction);
            await ConditionTable.InsertAsync(conn, transaction, "story_manager_node_conditions", "node", formKey, record.Conditions, subject);
        }
    }

    public partial class ESMLoader
    {
        /// <summary>The three node records fill one table, each under its own record type in <c>records</c>.</summary>
        internal static RecordJob StoryManagerJob() => new(
            ["story_manager_nodes", "story_manager_node_quests", "story_manager_node_conditions"], ["SMEN", "SMBN", "SMQN"],
            async (loader, context, conn, transaction) =>
            {
                var processor = new StoryManagerNodeProcessor();
                await loader.ProcessGroupAsync<IAStoryManagerNodeGetter>(context.File.EnumerateMajorRecords<IStoryManagerEventNodeGetter>(), "SMEN", conn, processor, transaction);
                await loader.ProcessGroupAsync<IAStoryManagerNodeGetter>(context.File.EnumerateMajorRecords<IStoryManagerBranchNodeGetter>(), "SMBN", conn, processor, transaction);
                await loader.ProcessGroupAsync<IAStoryManagerNodeGetter>(context.File.EnumerateMajorRecords<IStoryManagerQuestNodeGetter>(), "SMQN", conn, processor, transaction);
            },
            CountWork: (_, file, _) => CountGroup(file.EnumerateMajorRecords<IStoryManagerEventNodeGetter>())
                + CountGroup(file.EnumerateMajorRecords<IStoryManagerBranchNodeGetter>())
                + CountGroup(file.EnumerateMajorRecords<IStoryManagerQuestNodeGetter>()));
    }
}
