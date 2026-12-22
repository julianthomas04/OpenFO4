using Dapper;
using SharpBSABA2;
using SharpBSABA2.BA2Util;

namespace AssetConverter.Audio
{
    /// <summary>One row of <c>sound_file_loops</c>: the loop of the sound file that converts to <paramref name="FileKey"/>.</summary>
    internal sealed record SoundFileLoopRow(string FileKey, long LoopStart, long LoopEnd, long PlayCount, long SampleRate);

    /// <summary>Loops found, and one message per WAV whose loop data is unusable (that file has no row).</summary>
    internal sealed record SoundFileLoopScan(IReadOnlyList<SoundFileLoopRow> Rows, IReadOnlyList<string> Failures);

    /// <summary>
    /// Fills <c>sound_file_loops</c> from the <c>smpl</c> chunks of the WAV files in the game's sound archives. Each entry the audio
    /// conversion converts is inflated in memory and its chunks are read (<c>smpl</c> follows the sample data, so the entry is read
    /// whole); nothing is extracted to disk and no sound is decoded. The conversion keeps
    /// every file's sample rate (see <see cref="FlacEncoding"/>), so the frame positions hold for the converted FLAC as they are.
    /// </summary>
    internal static class SoundFileLoops
    {
        /// <summary>The loops of the WAV entries among <paramref name="sources"/>, each given with a reader of its bytes.</summary>
        public static SoundFileLoopScan Collect(IEnumerable<(AudioEntry Entry, Func<byte[]> Read)> sources)
        {
            var rows = new List<SoundFileLoopRow>();
            var failures = new List<string>();
            foreach (var (entry, read) in sources.Where(source => source.Entry.Container == AudioContainer.Wav))
            {
                try
                {
                    if (WavLoops.Read(read()) is { } loop)
                        rows.Add(new SoundFileLoopRow(entry.Key, loop.Start, loop.End, loop.PlayCount, loop.SampleRate));
                }
                catch (Exception ex) when (ex is InvalidDataException or IOException)
                {
                    failures.Add($"'{entry.Path}': {ex.Message}");
                }
            }
            return new SoundFileLoopScan([.. rows.OrderBy(row => row.FileKey, StringComparer.Ordinal)], failures);
        }

        /// <summary>Replaces the table's rows with <paramref name="rows"/> in one transaction.</summary>
        public static void WriteTable(string dbPath, IReadOnlyList<SoundFileLoopRow> rows)
        {
            if (!File.Exists(dbPath)) throw new FileNotFoundException($"No database at {dbPath}; build it first (esm-only).", dbPath);
            using var manager = new DatabaseManager(dbPath);
            manager.InitializeAsync(bulkLoad: false).GetAwaiter().GetResult();
            var connection = manager.Connection;
            using var transaction = connection.BeginTransaction();
            connection.Execute("DELETE FROM sound_file_loops", transaction: transaction);
            connection.Execute(
                @"INSERT INTO sound_file_loops (file_key, loop_start, loop_end, play_count, sample_rate)
                  VALUES (@FileKey, @LoopStart, @LoopEnd, @PlayCount, @SampleRate)", rows, transaction);
            transaction.Commit();
        }

        /// <summary>
        /// Reads the loops of the game's sound archives and writes the table. A WAV with unusable loop data gets no row; the rows of every
        /// other file are written first, then the step fails naming each such file.
        /// </summary>
        /// <exception cref="AudioConversionException">An archive is missing or cannot be opened.</exception>
        /// <exception cref="SoundFileLoopsException">Some WAVs have unusable loop data.</exception>
        public static int RunOnGame(string dbPath, string gameDataDirectory)
        {
            AudioConversion.RequireArchives(gameDataDirectory);
            var archives = new List<BA2>();
            try
            {
                foreach (string name in AudioLayout.Archives)
                    archives.Add(Open(Path.Combine(gameDataDirectory, name)));
                var plan = AudioPlan.Build([.. archives.Select(archive => archive.Files.Select(file => file.FullPath))]);
                var scan = Collect(archives.SelectMany((archive, index) => Sources(archive, plan[index])));
                WriteTable(dbPath, scan.Rows);
                Console.WriteLine($"[SoundFileLoops] {scan.Rows.Count} sound files have a loop");
                // Fails after writing, like DoorTriggerBounds (door_trigger_bounds.cs:138): a malformed source stops the install with the names of all bad inputs.
                if (scan.Failures.Count > 0) throw new SoundFileLoopsException(scan.Failures);
                return scan.Rows.Count;
            }
            finally
            {
                foreach (var archive in archives) archive.Close();
            }
        }

        private static IEnumerable<(AudioEntry Entry, Func<byte[]> Read)> Sources(BA2 archive, IReadOnlyList<AudioEntry> entries)
        {
            var files = new Dictionary<string, ArchiveEntry>(ArchivePath.Comparer);
            foreach (ArchiveEntry file in archive.Files) files[file.FullPath] = file;
            return entries.OrderBy(entry => files[entry.Path].Offset).Select(entry =>
            {
                ArchiveEntry file = files[entry.Path];
                return (entry, (Func<byte[]>)(() => file.GetDataStream().ToArray()));
            });
        }

        private static BA2 Open(string path)
        {
            try
            {
                return new BA2(path);
            }
            catch (Exception ex) when (ex is IOException or InvalidDataException or UnauthorizedAccessException)
            {
                throw new AudioConversionException($"Failed to open '{path}' (corrupt or locked).", ex);
            }
        }
    }

    internal sealed class SoundFileLoopsException(IReadOnlyList<string> failures)
        : ConversionStepException($"{failures.Count} sound file(s) have unusable loop data and no loop row: {string.Join("; ", failures)}")
    {
        public IReadOnlyList<string> Failures { get; } = failures;
    }
}
