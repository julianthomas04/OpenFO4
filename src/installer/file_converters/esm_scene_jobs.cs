using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    internal sealed class SceneProcessor : BaseRecordProcessor<ISceneGetter>
    {
        protected override Task ProcessSpecificRecordAsync(ISceneGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction) =>
            conn.ExecuteAsync(
                "INSERT OR REPLACE INTO scenes (form_key, editor_id, quest) VALUES (@FormKey, @EditorId, @Quest)",
                new { FormKey = formKey, EditorId = record.EditorID, Quest = LinkKey.Text(record.Quest) }, transaction);
    }
}
