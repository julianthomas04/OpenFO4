using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    /// <summary>
    /// TERM: the terminal's own texts and model, its furniture markers, its menu items and body texts, and the holotapes it holds.
    /// Texts arrive resolved in the installed language, because the loader reads the plugin through the extracted string tables.
    /// </summary>
    public class TerminalProcessor : BaseRecordProcessor<ITerminalGetter>
    {
        private sealed record HolotapeRow(string Terminal, int Ord, string Holotape, int Count);

        protected override async Task ProcessSpecificRecordAsync(ITerminalGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO terminals (form_key, editor_id, name, header_text, welcome_text, model_path, marker_model)
                  VALUES (@FormKey, @EditorId, @Name, @HeaderText, @WelcomeText, @ModelPath, @MarkerModel)",
                new
                {
                    FormKey = formKey,
                    EditorId = record.EditorID,
                    Name = record.Name?.String,
                    HeaderText = record.HeaderText?.String,
                    WelcomeText = record.WelcomeText?.String,
                    ModelPath = record.Model?.File,
                    MarkerModel = ModelPaths.Lower(record.MarkerModel),
                }, transaction);

            await InsertMarkersAsync(record, formKey, conn, transaction);
            await InsertMenuItemsAsync(record, formKey, conn, transaction);
            await InsertBodyTextsAsync(record, formKey, conn, transaction);
            await InsertHolotapesAsync(record, formKey, conn, transaction);
        }

        private static async Task InsertMarkersAsync(ITerminalGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            var rows = (record.MarkerParameters ?? []).Select((parameters, ord) =>
            {
                var marker = FurnitureMarker.Of(parameters);
                string subject = $"TERM {formKey} ({record.EditorID}) marker {ord}";
                return new
                {
                    Terminal = formKey,
                    Ord = ord,
                    OffsetX = RequireFinite(marker.Offset.X, subject, "offset X"),
                    OffsetY = RequireFinite(marker.Offset.Y, subject, "offset Y"),
                    OffsetZ = RequireFinite(marker.Offset.Z, subject, "offset Z"),
                    RotationZ = RequireFinite(marker.RotationZ, subject, "rotation Z"),
                    marker.Keyword,
                    marker.EntryTypes,
                };
            }).ToList();
            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO terminal_markers (terminal, ord, offset_x, offset_y, offset_z, rotation_z, keyword, entry_types)
                  VALUES (@Terminal, @Ord, @OffsetX, @OffsetY, @OffsetZ, @RotationZ, @Keyword, @EntryTypes)", rows, transaction);
        }

        private static float RequireFinite(float value, string subject, string field) =>
            float.IsFinite(value) ? value : throw new UnsupportedEsmDataException($"{subject}: the {field} is {value}, which the database cannot store.");

        private static async Task InsertMenuItemsAsync(ITerminalGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            var rows = (record.MenuItems ?? []).Select((item, ord) => new
            {
                Terminal = formKey,
                Ord = ord,
                ItemId = (int)item.ItemId,
                ItemType = (int)item.Type,
                ItemText = item.ItemText.String,
                ResponseText = item.ResponseText?.String,
                DisplayText = item.DisplayText?.String,
                Image = item.ImageFile,
                Submenu = LinkKey.Text(item.Submenu),
            }).ToList();
            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO terminal_menu_items (terminal, ord, item_id, item_type, item_text, response_text, display_text, image, submenu)
                  VALUES (@Terminal, @Ord, @ItemId, @ItemType, @ItemText, @ResponseText, @DisplayText, @Image, @Submenu)", rows, transaction);
        }

        private static async Task InsertBodyTextsAsync(ITerminalGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            var rows = (record.BodyTexts ?? []).Select((body, ord) => new { Terminal = formKey, Ord = ord, Text = body.Text.String }).ToList();
            await conn.ExecuteAsync("INSERT OR REPLACE INTO terminal_body_texts (terminal, ord, text) VALUES (@Terminal, @Ord, @Text)", rows, transaction);
        }

        private async Task InsertHolotapesAsync(ITerminalGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            var rows = new List<HolotapeRow>();
            foreach (var (entry, ord) in (record.Holotapes ?? []).Select((entry, ord) => (entry, ord)))
            {
                if (LinkKey.Text(entry.Holotape) is not { } holotape)
                {
                    WarnSkippedRow("terminal_holotapes", $"{formKey}#{ord}", "the holotape link is null");
                    continue;
                }
                rows.Add(new HolotapeRow(formKey, ord, holotape, entry.Count));
            }
            await conn.ExecuteAsync("INSERT OR REPLACE INTO terminal_holotapes (terminal, ord, holotape, count) VALUES (@Terminal, @Ord, @Holotape, @Count)", rows, transaction);
        }
    }
}
