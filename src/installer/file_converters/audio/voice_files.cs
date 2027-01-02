using System.Globalization;
using System.Text.RegularExpressions;
using Dapper;

namespace AssetConverter.Audio
{
    /// <summary>One row of <c>voice_files</c>: the converted file of one response of one dialogue line.</summary>
    /// <param name="Info">The INFO form key as <c>topic_infos.form_key</c> spells it, such as <c>0ABC12:Example0.esm</c>.</param>
    internal sealed record VoiceFileRow(string Info, string VoiceType, int ResponseNumber, string FileKey);

    /// <summary>The voice lines found and how many voice files are no dialogue line (converted, but without a row).</summary>
    internal sealed record VoiceFileScan(IReadOnlyList<VoiceFileRow> Rows, int UnmatchedCount);

    /// <summary>
    /// Fills <c>voice_files</c> from the listing of the game's voice archives: an entry named
    /// <c>Sound\Voice\&lt;plugin&gt;\&lt;voice type&gt;\00&lt;6 hex&gt;_&lt;response&gt;.fuz</c> is the response of the INFO with that object id of the plugin
    /// (the first byte of the 8 hex digits is the load order byte, always 00). The file key is the key the audio conversion gives the entry,
    /// since both come from the same plan. No entry content is read.
    /// </summary>
    internal static partial class VoiceFiles
    {
        [GeneratedRegex(@"^Sound\\Voice\\(?<plugin>[^\\]+)\\(?<voiceType>[^\\]+)\\00(?<info>[0-9A-Fa-f]{6})_(?<response>[0-9]+)\.fuz$", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant)]
        private static partial Regex LineName();

        /// <summary>Sorts the voice entries among <paramref name="entries"/> into lines (rows) and other voice files (counted).</summary>
        /// <exception cref="VoiceFilesException">Two entries name the same response of the same line.</exception>
        public static VoiceFileScan Collect(IEnumerable<AudioEntry> entries)
        {
            var rows = new List<VoiceFileRow>();
            int unmatched = 0;
            foreach (var entry in entries.Where(entry => entry.Container == AudioContainer.Fuze))
            {
                if (Parse(entry) is { } row) rows.Add(row);
                else unmatched++;
            }
            RejectDuplicates(rows);
            return new VoiceFileScan([.. rows.OrderBy(row => row.FileKey, StringComparer.Ordinal)], unmatched);
        }

        private static VoiceFileRow? Parse(AudioEntry entry)
        {
            var match = LineName().Match(ArchivePath.Normalize(entry.Path));
            if (!match.Success || !int.TryParse(match.Groups["response"].ValueSpan, NumberStyles.None, CultureInfo.InvariantCulture, out int response))
                return null;
            string info = $"{match.Groups["info"].Value.ToUpperInvariant()}:{match.Groups["plugin"].Value}";
            return new VoiceFileRow(info, match.Groups["voiceType"].Value, response, entry.Key);
        }

        private static void RejectDuplicates(IEnumerable<VoiceFileRow> rows)
        {
            var duplicates = rows.GroupBy(row => (row.Info.ToUpperInvariant(), row.VoiceType.ToUpperInvariant(), row.ResponseNumber))
                .Where(group => group.Count() > 1).Select(Describe).ToList();
            if (duplicates.Count > 0) throw new VoiceFilesException(duplicates);
        }

        private static string Describe(IGrouping<(string, string, int), VoiceFileRow> response)
        {
            var first = response.First();
            return $"response {first.ResponseNumber} of {first.Info} for voice type {first.VoiceType}: {string.Join(" and ", response.Select(row => $"'{row.FileKey}'"))}";
        }

        /// <summary>Replaces the table's rows with <paramref name="rows"/> in one transaction.</summary>
        public static void WriteTable(string dbPath, IReadOnlyList<VoiceFileRow> rows)
        {
            if (!File.Exists(dbPath)) throw new FileNotFoundException($"No database at {dbPath}; build it first (esm-only).", dbPath);
            using var manager = new DatabaseManager(dbPath);
            manager.InitializeAsync(bulkLoad: false).GetAwaiter().GetResult();
            var connection = manager.Connection;
            using var transaction = connection.BeginTransaction();
            connection.Execute("DELETE FROM voice_files", transaction: transaction);
            connection.Execute(
                @"INSERT INTO voice_files (info, voice_type, response_number, file_key)
                  VALUES (@Info, @VoiceType, @ResponseNumber, @FileKey)", rows, transaction);
            transaction.Commit();
        }

        /// <exception cref="AudioConversionException">An archive is missing or cannot be opened.</exception>
        /// <exception cref="VoiceFilesException">Two entries name the same response of the same line.</exception>
        public static VoiceFileScan Scan(string gameDataDirectory)
        {
            using var game = GameAudioArchives.Open(gameDataDirectory);
            return Collect(game.Plan.SelectMany(entries => entries));
        }

        /// <summary>Replaces the table with the rows of <paramref name="scan"/>.</summary>
        public static void WriteScan(string dbPath, VoiceFileScan scan)
        {
            WriteTable(dbPath, scan.Rows);
            Console.WriteLine($"[VoiceFiles] {scan.Rows.Count} dialogue responses have a voice file; {scan.UnmatchedCount} other voice files are converted without a row");
        }

        /// <exception cref="AudioConversionException">An archive is missing or cannot be opened.</exception>
        /// <exception cref="VoiceFilesException">Two entries name the same response of the same line.</exception>
        public static int RunOnGame(string dbPath, string gameDataDirectory)
        {
            var scan = Scan(gameDataDirectory);
            WriteScan(dbPath, scan);
            return scan.Rows.Count;
        }
    }
    internal sealed class VoiceFilesException(IReadOnlyList<string> duplicates)
        : ConversionStepException($"{duplicates.Count} dialogue response(s) have more than one voice file: {string.Join("; ", duplicates)}")
    {
        public IReadOnlyList<string> Duplicates { get; } = duplicates;
    }
}
