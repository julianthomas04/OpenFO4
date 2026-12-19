using System.Collections.Concurrent;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins.Aspects;
using Mutagen.Bethesda.Plugins.Exceptions;
using Mutagen.Bethesda.Plugins.Records;

namespace AssetConverter.Scripts
{
    /// <summary>A record whose script data Mutagen could not read, with the error; its rows are left out.</summary>
    internal sealed record UnreadableScriptRecord(string FormKey, string? EditorId, string Error);

    /// <summary>The records the script data jobs of one run could not read.</summary>
    internal sealed class ScriptReadLog
    {
        private readonly ConcurrentQueue<UnreadableScriptRecord> _unreadable = new();

        public IReadOnlyList<UnreadableScriptRecord> Unreadable => [.. _unreadable.OrderBy(record => record.FormKey, StringComparer.Ordinal)];

        public void Add(UnreadableScriptRecord record) => _unreadable.Enqueue(record);
    }

    /// <summary>
    /// The record jobs that fill the script tables from the plugin: <c>script_attachments</c> and <c>script_fragments</c> from every record with a
    /// virtual machine adapter, <c>placed_linked_refs</c> from the placed references and <c>form_keywords</c> from every keyword-carrying record. They own
    /// no <c>records</c> rows, so they run as a table reload of their own, never as part of the import that builds the database.
    /// </summary>
    internal static class ScriptDataJobs
    {
        public const string AttachmentsTable = "script_attachments";
        public const string FragmentsTable = "script_fragments";
        public const string LinkedRefsTable = "placed_linked_refs";
        public const string FormKeywordsTable = "form_keywords";

        public static readonly string[] AttachmentColumns = ["owner_form_key", "owner_kind", "alias_id", "ord", "script_name", "flags", "properties"];
        public static readonly string[] FragmentColumns = ["owner_form_key", "kind", "ord", "stage", "stage_index", "fragment_index", "flags", "script_name", "function_name"];
        public static readonly string[] LinkedRefColumns = ["ref", "ord", "keyword", "target"];
        public static readonly string[] FormKeywordColumns = ["form_key", "keyword_form_key"];

        public static IReadOnlyList<string> Tables { get; } = [AttachmentsTable, FragmentsTable, LinkedRefsTable, FormKeywordsTable];

        /// <param name="log">Collects the records whose script data could not be read.</param>
        public static IReadOnlyList<RecordJob> Create(ScriptReadLog log) =>
        [
            new([AttachmentsTable, FragmentsTable], [], (_, context, conn, transaction) => WriteScripts(context.File, log, conn, transaction)),
            new([LinkedRefsTable], [], (_, context, conn, transaction) => WriteLinkedRefs(context.File, conn, transaction)),
            new([FormKeywordsTable], [], (_, context, conn, transaction) => WriteFormKeywords(context.File, conn, transaction)),
        ];

        private static Task WriteScripts(IFallout4ModGetter file, ScriptReadLog log, SqliteConnection conn, SqliteTransaction? transaction)
        {
            var attachments = new List<object?[]>();
            var fragments = new List<object?[]>();
            foreach (var record in file.EnumerateMajorRecords<IHaveVirtualMachineAdapterGetter>())
            {
                if (!ScriptRecord.IsKept(record)) continue;
                ScriptRecord script;
                try
                {
                    script = ScriptRecord.Read(record);
                }
                // Mutagen's VMAD reader throws NotImplementedException for a property type it has no reader for.
                catch (Exception ex) when (ReadFailureTally.IsReadFailure(ex) || ex is EndOfStreamException or MalformedDataException or NotImplementedException)
                {
                    log.Add(new UnreadableScriptRecord(record.FormKey.ToString(), record.EditorID, $"{ex.GetType().Name}: {ex.Message}"));
                    continue;
                }
                attachments.AddRange(script.Attachments.Select(row => row.Values()));
                fragments.AddRange(script.Fragments.Select(row => row.Values()));
            }
            BatchInsert.Execute(conn, transaction, AttachmentsTable, AttachmentColumns, attachments);
            BatchInsert.Execute(conn, transaction, FragmentsTable, FragmentColumns, fragments);
            Console.WriteLine($"  {attachments.Count} script attachments and {fragments.Count} script fragments read.");
            return Task.CompletedTask;
        }

        private static Task WriteLinkedRefs(IFallout4ModGetter file, SqliteConnection conn, SqliteTransaction? transaction)
        {
            var rows = new List<object?[]>();
            foreach (var placed in file.EnumerateMajorRecords<IPlacedGetter>())
            {
                if (!PlacedReferences.IsKept(placed)) continue;
                IReadOnlyList<ILinkedReferencesGetter> links = placed switch
                {
                    IPlacedObjectGetter placedObject => placedObject.LinkedReferences,
                    IPlacedNpcGetter placedNpc => placedNpc.LinkedReferences,
                    _ => [],
                };
                string reference = placed.FormKey.ToString();
                // A link without a target is left out and keeps its position, so the order is the link's index in the record.
                for (int order = 0; order < links.Count; order++)
                {
                    if (links[order].Reference.IsNull) continue;
                    string? keyword = links[order].KeywordOrReference.IsNull ? null : links[order].KeywordOrReference.FormKey.ToString();
                    rows.Add([reference, order, keyword, links[order].Reference.FormKey.ToString()]);
                }
            }
            BatchInsert.Execute(conn, transaction, LinkedRefsTable, LinkedRefColumns, rows);
            return Task.CompletedTask;
        }

        private static Task WriteFormKeywords(IFallout4ModGetter file, SqliteConnection conn, SqliteTransaction? transaction)
        {
            var rows = new List<object?[]>();
            foreach (var keyworded in file.EnumerateMajorRecords<IKeywordedGetter<IKeywordGetter>>())
            {
                var record = (IMajorRecordGetter)keyworded;
                if ((record.MajorRecordFlagsRaw & RecordFlags.Deleted) != 0 || keyworded.Keywords is not { } keywords) continue;
                string formKey = record.FormKey.ToString();
                rows.AddRange(keywords.Where(keyword => !keyword.IsNull).Select(keyword => new object?[] { formKey, keyword.FormKey.ToString() }));
            }
            BatchInsert.Execute(conn, transaction, FormKeywordsTable, FormKeywordColumns, rows);
            return Task.CompletedTask;
        }
    }
}
