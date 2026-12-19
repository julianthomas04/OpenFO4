using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    /// <summary>
    /// DIAL: the topic's quest link, and one <c>topic_infos</c> row for each INFO nested under the topic. Mutagen holds an INFO only
    /// inside its topic, so this is where the parent is known; <c>dialog_responseses</c> keeps the INFO records themselves.
    /// </summary>
    internal sealed class DialogTopicProcessor : BaseRecordProcessor<IDialogTopicGetter>
    {
        protected override async Task ProcessSpecificRecordAsync(IDialogTopicGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO dialog_topics (form_key, editor_id, quest) VALUES (@FormKey, @EditorId, @Quest)",
                new { FormKey = formKey, EditorId = record.EditorID, Quest = LinkKey.Text(record.Quest) }, transaction);
            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO topic_infos (form_key, topic) VALUES (@FormKey, @Topic)",
                record.Responses.Select(info => new { FormKey = info.FormKey.ToString(), Topic = formKey }).ToList(), transaction);
        }
    }
}
