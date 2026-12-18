using System.Globalization;
using Dapper;
using Microsoft.Data.Sqlite;

namespace AssetConverter.Scripts
{
    /// <summary>
    /// What a script install left: the compiled scripts written and the archives that overrode each other, the rows of each script table, the
    /// attached script names without a compiled script, and the records whose script data could not be read.
    /// </summary>
    internal sealed record ScriptInstallSummary(
        ScriptExtractionResult Extraction,
        IReadOnlyList<(string Table, long Rows)> TableRows,
        IReadOnlyList<(string OwnerKind, long Rows)> AttachmentsPerOwnerKind,
        IReadOnlyList<(string Kind, long Rows)> FragmentsPerKind,
        long DistinctScriptNames,
        IReadOnlyList<string> ScriptsWithoutPex,
        IReadOnlyList<UnreadableScriptRecord> Unreadable)
    {
        private const int Listed = 20;

        /// <summary>Reads the script tables of <paramref name="databasePath"/> and checks every attached name against <paramref name="scriptsOut"/>.</summary>
        /// <exception cref="SqliteException">The database cannot be read.</exception>
        public static ScriptInstallSummary Collect(string databasePath, string scriptsOut, ScriptExtractionResult extraction, ScriptReadLog log)
        {
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = databasePath, Mode = SqliteOpenMode.ReadOnly, Pooling = false }.ToString());
            connection.Open();
            var tableRows = ScriptDataJobs.Tables.Select(table => (table, connection.ExecuteScalar<long>($"SELECT COUNT(*) FROM {table}"))).ToList();
            var perOwnerKind = connection.Query<(string, long)>(
                $"SELECT owner_kind, COUNT(*) FROM {ScriptDataJobs.AttachmentsTable} GROUP BY owner_kind ORDER BY owner_kind").ToList();
            var perFragmentKind = connection.Query<(string, long)>(
                $"SELECT kind, COUNT(*) FROM {ScriptDataJobs.FragmentsTable} GROUP BY kind ORDER BY kind").ToList();
            var names = connection.Query<string>(
                $"SELECT DISTINCT script_name FROM {ScriptDataJobs.AttachmentsTable} WHERE script_name <> '' ORDER BY script_name").ToList();
            var withoutPex = names.Where(name => !File.Exists(Path.Combine(scriptsOut, ScriptPaths.OfScriptName(name)))).ToList();
            return new ScriptInstallSummary(extraction, tableRows, perOwnerKind, perFragmentKind, names.Count, withoutPex, log.Unreadable);
        }

        public void Print(TextWriter output)
        {
            var invariant = CultureInfo.InvariantCulture;
            output.WriteLine(string.Format(invariant, "Scripts: {0:N0} .pex files written ({1:N0} bytes).", Extraction.Files, Extraction.Bytes));
            output.WriteLine(string.Format(invariant, "  {0:N0} scripts are in more than one source; the later source won:", Extraction.Overrides.Count));
            foreach (var entry in Extraction.Overrides.Take(Listed))
                output.WriteLine($"    {entry.Destination}: {entry.Winner} (over {string.Join(", ", entry.Overridden)})");
            if (Extraction.Rejected.Count > 0)
            {
                output.WriteLine(string.Format(invariant, "  WARNING: {0:N0} archive entries were skipped because their path leaves the scripts folder:", Extraction.Rejected.Count));
                foreach (var rejected in Extraction.Rejected.Take(Listed))
                    output.WriteLine($"    {rejected.Source}: {rejected.EntryPath}");
            }
            foreach (var (table, rows) in TableRows)
                output.WriteLine(string.Format(invariant, "  {0}: {1:N0} rows", table, rows));
            foreach (var (kind, rows) in AttachmentsPerOwnerKind)
                output.WriteLine(string.Format(invariant, "    owner kind {0}: {1:N0}", kind, rows));
            foreach (var (kind, rows) in FragmentsPerKind)
                output.WriteLine(string.Format(invariant, "    fragment kind {0}: {1:N0}", kind, rows));
            output.WriteLine(string.Format(invariant, "  {0:N0} distinct script names attached.", DistinctScriptNames));
            output.WriteLine(string.Format(invariant, "  {0:N0} attached script names have no .pex file{1}", ScriptsWithoutPex.Count, ScriptsWithoutPex.Count > 0 ? ":" : "."));
            foreach (string name in ScriptsWithoutPex.Take(Listed))
                output.WriteLine($"    {name}");
            output.WriteLine(string.Format(invariant, "  {0:N0} records whose script data could not be read{1}", Unreadable.Count, Unreadable.Count > 0 ? ":" : "."));
            foreach (var record in Unreadable)
                output.WriteLine($"    {record.FormKey} ({record.EditorId ?? "no editor id"}): {record.Error}");
        }
    }
}
