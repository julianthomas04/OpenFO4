using AssetConverter;
using AssetConverter.Audio;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests.Audio
{
    /// <summary>
    /// Reads the loop points of the sound archives of the install named by <c>OPENFO4_FO4_PATH</c>, read-only, into a database in a
    /// temporary folder; skipped without an install.
    /// </summary>
    public sealed class SoundFileLoopsRealInstallTests : IDisposable
    {
        const string KlaxonKey = "sound/fx/obj/klaxon/obj_vault_111_klaxon_2d_01_lpm.flac";
        const int LoopedFileCount = 659;

        readonly TempDirectory _directory = new();
        readonly string _game;

        public SoundFileLoopsRealInstallTests()
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");
            _game = game!;
        }

        string DbPath => Path.Combine(_directory.Path, "data.db");

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(DbPath);
            _directory.Dispose();
        }

        [Fact]
        public void TheBaseGameHasTheKlaxonLoopAndTheDocumentedNumberOfLoopedFiles()
        {
            File.WriteAllBytes(DbPath, []);
            int written = SoundFileLoops.RunOnGame(DbPath, Path.Combine(_game, "Data"));

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DbPath, Pooling = false, Mode = SqliteOpenMode.ReadOnly }.ToString());
            connection.Open();
            var klaxon = connection.QuerySingle<(long Start, long End, long PlayCount, long Rate)>(
                "SELECT loop_start, loop_end, play_count, sample_rate FROM sound_file_loops WHERE file_key = @key", new { key = KlaxonKey });

            Assert.Equal((72000L, 287295L, 0L, 48000L), klaxon);
            Assert.Equal(LoopedFileCount, written);
            Assert.Equal(LoopedFileCount, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM sound_file_loops"));
            Assert.Equal(0L, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM sound_file_loops WHERE play_count <> 0"));
        }
    }
}
