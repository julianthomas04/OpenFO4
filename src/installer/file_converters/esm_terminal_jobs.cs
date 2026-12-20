using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    /// <summary>
    /// TERM: the terminal's own texts and model, and its furniture markers.
    /// Texts arrive resolved in the installed language, because the loader reads the plugin through the extracted string tables.
    /// </summary>
    public class TerminalProcessor : BaseRecordProcessor<ITerminalGetter>
    {
        protected override async Task ProcessSpecificRecordAsync(ITerminalGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO terminals (form_key, editor_id, name, header_text, welcome_text, model_path, marker_model)
                  VALUES (@FormKey, @EditorId, @Name, @HeaderText, @WelcomeText, @ModelPath, @MarkerModel)",
                new
                {
                    FormKey = formKey,
                    EditorId = record.EditorID,
                    Name = NullWhenBlank(record.Name?.String),
                    HeaderText = NullWhenBlank(record.HeaderText?.String),
                    WelcomeText = NullWhenBlank(record.WelcomeText?.String),
                    ModelPath = record.Model?.File,
                    MarkerModel = ModelPaths.Lower(record.MarkerModel),
                }, transaction);

            await InsertMarkersAsync(record, formKey, conn, transaction);
        }

        private static async Task InsertMarkersAsync(ITerminalGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            var rows = (record.MarkerParameters ?? []).Select((parameters, ord) =>
            {
                var marker = FurnitureMarker.Of(parameters);
                return new
                {
                    Terminal = formKey,
                    Ord = ord,
                    OffsetX = marker.Offset.X,
                    OffsetY = marker.Offset.Y,
                    OffsetZ = marker.Offset.Z,
                    marker.RotationZ,
                    marker.Keyword,
                    marker.EntryTypes,
                };
            }).ToList();
            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO terminal_markers (terminal, ord, offset_x, offset_y, offset_z, rotation_z, keyword, entry_types)
                  VALUES (@Terminal, @Ord, @OffsetX, @OffsetY, @OffsetZ, @RotationZ, @Keyword, @EntryTypes)", rows, transaction);
        }
    }
}
