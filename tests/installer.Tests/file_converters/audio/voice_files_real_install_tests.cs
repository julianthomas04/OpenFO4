using AssetConverter;
using AssetConverter.Audio;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests.Audio
{
    /// <summary>
    /// Lists the voice archive of the install named by <c>OPENFO4_FO4_PATH</c>, read-only and without reading any entry, into a database in
    /// a temporary folder; skipped without an install.
    /// </summary>
    public sealed class VoiceFilesRealInstallTests : IDisposable
    {
        const int VoiceEntryCount = 116101;
        const int NonLineEntryCount = 2066;
        const int LineCount = 114035;
        const string AnchorInfo = "01F0F2:";

        readonly TempDirectory _directory = new();
        readonly string _game;

        public VoiceFilesRealInstallTests()
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no install.");
            _game = game!;
        }

        string DbPath => Path.Combine(_directory.Path, "data.db");

        static VoiceFileRow AnchoredRow(GameAudioArchives archives)
        {
            int index = AudioLayout.Archives.ToList().IndexOf(AudioLayout.VoicesArchive);
            string path = archives.Archives[index].Files
                .Select(file => file.FullPath)
                .First(path => path.EndsWith(@"\0001F0F2_1.fuz", StringComparison.OrdinalIgnoreCase));
            string[] parts = path.Split('\\');
            Assert.Equal(5, parts.Length);
            string key = path.Replace('\\', '/').ToLowerInvariant();
            return new VoiceFileRow(AnchorInfo + parts[2], parts[3], 1, key[..^4] + ".flac");
        }

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(DbPath);
            _directory.Dispose();
        }

        [Fact]
        public void TheVoicesArchiveHasTheDocumentedEntriesAndAnAnchoredLine()
        {
            using var archives = GameAudioArchives.Open(Path.Combine(_game, "Data"));
            var voices = archives.Plan[AudioLayout.Archives.ToList().IndexOf(AudioLayout.VoicesArchive)].Where(entry => entry.Container == AudioContainer.Fuze).ToList();
            var scan = VoiceFiles.Collect(voices);

            Assert.Equal(VoiceEntryCount, voices.Count);
            Assert.Equal(NonLineEntryCount, scan.UnmatchedCount);
            Assert.Equal(LineCount, scan.Rows.Count);
            Assert.Contains(AnchoredRow(archives), scan.Rows);
        }

        [Fact]
        public void TheGameRunFillsTheTable()
        {
            File.WriteAllBytes(DbPath, []);

            int written = VoiceFiles.RunOnGame(DbPath, Path.Combine(_game, "Data"));

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DbPath, Pooling = false, Mode = SqliteOpenMode.ReadOnly }.ToString());
            connection.Open();
            Assert.Equal(LineCount, written);
            Assert.Equal(LineCount, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM voice_files"));
            using var archives = GameAudioArchives.Open(Path.Combine(_game, "Data"));
            var row = AnchoredRow(archives);
            string? key = connection.ExecuteScalar<string>("SELECT file_key FROM voice_files WHERE info = @Info AND voice_type = @VoiceType AND response_number = @ResponseNumber", row);
            Assert.Equal(row.FileKey, key);
        }
    }
}
