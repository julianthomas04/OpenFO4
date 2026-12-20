using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    /// <summary>
    /// DIAL: the topic's quest link, and for each INFO nested under the topic its <c>topic_infos</c> row (place, ENAM flags), its
    /// conditions and its responses. Mutagen holds an INFO only inside its topic, so this is where the parent is known;
    /// <c>dialog_responseses</c> keeps the INFO records themselves. Field meanings follow xEdit's wbDefinitionsFO4.pas (INFO).
    /// </summary>
    internal sealed class DialogTopicProcessor : BaseRecordProcessor<IDialogTopicGetter>
    {
        internal static readonly string[] Tables = ["dialog_topics", "topic_infos", "topic_info_conditions", "info_responses"];

        protected override async Task ProcessSpecificRecordAsync(IDialogTopicGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO dialog_topics (form_key, editor_id, quest) VALUES (@FormKey, @EditorId, @Quest)",
                new { FormKey = formKey, EditorId = record.EditorID, Quest = LinkKey.Text(record.Quest) }, transaction);
            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO topic_infos (form_key, topic, ord, flags) VALUES (@FormKey, @Topic, @Ord, @Flags)",
                record.Responses.Select((info, ord) => new
                {
                    FormKey = info.FormKey.ToString(),
                    Topic = formKey,
                    Ord = ord,
                    Flags = (long)(info.Flags?.Flags ?? 0),
                }).ToList(), transaction);
            foreach (var info in record.Responses)
                await InsertInfoAsync(info, conn, transaction);
        }

        private static async Task InsertInfoAsync(IDialogResponsesGetter info, SqliteConnection conn, SqliteTransaction transaction)
        {
            string infoKey = info.FormKey.ToString();
            string subject = $"INFO {infoKey} ({info.EditorID})";
            await ConditionTable.InsertAsync(conn, transaction, "topic_info_conditions", "info", infoKey, info.Conditions, subject);
            DistinctKeys.Require(info.Responses.Select(response => response.ResponseNumber), subject, "response number");
            await conn.ExecuteAsync(
                @"INSERT INTO info_responses (info, response_number, ord, text, emotion, sound, speaker, output_override, stop_on_scene_end)
                  VALUES (@Info, @ResponseNumber, @Ord, @Text, @Emotion, @Sound, @Speaker, @OutputOverride, @StopOnSceneEnd)",
                info.Responses.Select((response, ord) => new
                {
                    Info = infoKey,
                    ResponseNumber = (long)response.ResponseNumber,
                    Ord = ord,
                    Text = string.IsNullOrWhiteSpace(response.Text?.String) ? null : response.Text.String,
                    Emotion = LinkKey.Text(response.Emotion),
                    Sound = LinkKey.Text(response.Sound),
                    Speaker = LinkKey.Text(info.Speaker),
                    OutputOverride = LinkKey.Text(info.AudioOutputOverride),
                    StopOnSceneEnd = response.StopOnSceneEnd,
                }).ToList(), transaction);
        }
    }
}
