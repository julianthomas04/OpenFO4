using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Strings;

namespace AssetConverter
{
    /// <summary>
    /// TERM: the terminal's own texts and model, its furniture markers, its menu items and body texts with their conditions, and the holotapes it holds.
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
                    Name = ReadText(record.Name, formKey, "terminals.name"),
                    HeaderText = ReadText(record.HeaderText, formKey, "terminals.header_text"),
                    WelcomeText = ReadText(record.WelcomeText, formKey, "terminals.welcome_text"),
                    ModelPath = record.Model?.File,
                    MarkerModel = ModelPaths.Lower(record.MarkerModel),
                }, transaction);

            await InsertMarkersAsync(record, formKey, conn, transaction);
            await InsertMenuItemsAsync(record, formKey, conn, transaction);
            await InsertBodyTextsAsync(record, formKey, conn, transaction);
            await InsertHolotapesAsync(record, formKey, conn, transaction);
        }

        /// <summary>
        /// The text as read. A localized text whose string id is not zero but resolves to nothing is stored as NULL like an absent one,
        /// and named in a warning, because the string resolver stays silent about it. An id of 0 means the record has no text, and an
        /// inline text has no id: neither warns.
        /// </summary>
        private static string? ReadText(ITranslatedStringGetter? text, string formKey, string field)
        {
            string? value = text?.String;
            if (value is null && text is IOptionalStringsKeyGetter { StringsKey: { } stringId and not 0 })
                Console.WriteLine($"  WARNING: {formKey} {field}: string id 0x{stringId:X8} has no entry in the string tables, stored as NULL");
            return value;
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
                ItemText = ReadText(item.ItemText, formKey, $"terminal_menu_items[{ord}].item_text"),
                ResponseText = ReadText(item.ResponseText, formKey, $"terminal_menu_items[{ord}].response_text"),
                DisplayText = ReadText(item.DisplayText, formKey, $"terminal_menu_items[{ord}].display_text"),
                Image = item.ImageFile,
                Submenu = LinkKey.Text(item.Submenu),
            }).ToList();
            await conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO terminal_menu_items (terminal, ord, item_id, item_type, item_text, response_text, display_text, image, submenu)
                  VALUES (@Terminal, @Ord, @ItemId, @ItemType, @ItemText, @ResponseText, @DisplayText, @Image, @Submenu)", rows, transaction);
            foreach (var (item, ord) in (record.MenuItems ?? []).Select((item, ord) => (item, ord)))
                await ConditionTable.InsertAsync(conn, transaction, "terminal_menu_item_conditions", [("terminal", formKey), ("item_ord", ord)], item.Conditions, $"TERM {formKey} ({record.EditorID}) menu item {ord}");
        }

        private static async Task InsertBodyTextsAsync(ITerminalGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            var rows = (record.BodyTexts ?? []).Select((body, ord) => new { Terminal = formKey, Ord = ord, Text = ReadText(body.Text, formKey, $"terminal_body_texts[{ord}].text") }).ToList();
            await conn.ExecuteAsync("INSERT OR REPLACE INTO terminal_body_texts (terminal, ord, text) VALUES (@Terminal, @Ord, @Text)", rows, transaction);
            foreach (var (body, ord) in (record.BodyTexts ?? []).Select((body, ord) => (body, ord)))
                await ConditionTable.InsertAsync(conn, transaction, "terminal_body_text_conditions", [("terminal", formKey), ("body_ord", ord)], body.Conditions, $"TERM {formKey} ({record.EditorID}) body text {ord}");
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
