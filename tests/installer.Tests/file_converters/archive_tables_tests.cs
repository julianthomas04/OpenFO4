using AssetConverter;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    public sealed class ArchiveTablesTests : IDisposable
    {
        readonly TempDirectory _directory = new();
        string DbPath => Path.Combine(_directory.Path, "data.db");

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(DbPath);
            _directory.Dispose();
        }

        [Fact]
        public void PrepareArchiveTableReportsConversionReadFailure()
        {
            File.WriteAllBytes(DbPath, []);
            var errors = new List<string>();
            var write = ArchiveTables.PrepareArchiveTable("voice_files", DbPath, _directory.Path, errors.Add,
                (_, _) => throw new FfmpegException("synthetic conversion failure"));

            Assert.Null(write);
            Assert.Equal("Table voice_files could not be read from the game's archives: synthetic conversion failure",
                Assert.Single(errors));
        }

        [Fact]
        public void PreparedWriteReportsSqliteFailure()
        {
            File.WriteAllBytes(DbPath, [1, 2, 3, 4]);
            var errors = new List<string>();
            var write = ArchiveTables.PrepareArchiveTable("voice_files", DbPath, _directory.Path, errors.Add,
                (_, _) => path =>
                {
                    using var connection = new SqliteConnection(new SqliteConnectionStringBuilder
                    { DataSource = path, Pooling = false }.ToString());
                    connection.Open();
                    connection.Execute("SELECT * FROM sqlite_master");
                });

            Assert.NotNull(write);
            Assert.False(write());
            Assert.StartsWith("Table voice_files could not be written:", Assert.Single(errors));
        }

        [Fact]
        public void PreparedArchiveTableWritesRowsSuccessfully()
        {
            string game = Path.Combine(_directory.Path, "game");
            string data = Path.Combine(game, "Data");
            Directory.CreateDirectory(data);
            File.WriteAllBytes(Path.Combine(data, "Fallout4 - Sounds.ba2"), Archives.Ba2Builder.Gnrl([]));
            File.WriteAllBytes(Path.Combine(data, "Fallout4 - Startup.ba2"), Archives.Ba2Builder.Gnrl([]));
            File.WriteAllBytes(Path.Combine(data, "Fallout4 - Voices.ba2"), Archives.Ba2Builder.Gnrl(
                [new Archives.Ba2File(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz", [1], false)]));
            File.WriteAllBytes(DbPath, []);
            var errors = new List<string>();
            var write = ArchiveTables.PrepareArchiveTable("voice_files", DbPath, game, errors.Add);

            Assert.NotNull(write);
            Assert.True(write());
            Assert.Empty(errors);
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder
            { DataSource = DbPath, Pooling = false }.ToString());
            connection.Open();
            Assert.Equal(1, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM voice_files"));
        }

        [Fact]
        public void PrepareArchiveTableReturnsNullAndReportsMissingDatabase()
        {
            var errors = new List<string>();
            var write = ArchiveTables.PrepareArchiveTable("voice_files", DbPath, _directory.Path, errors.Add);

            Assert.Null(write);
            Assert.Equal($"No database at {DbPath}; run esm-only without --tables first.", Assert.Single(errors));
        }

        [Fact]
        public void PrepareArchiveTableReportsReadFailure()
        {
            File.WriteAllBytes(DbPath, []);
            var errors = new List<string>();
            var write = ArchiveTables.PrepareArchiveTable("voice_files", DbPath, _directory.Path, errors.Add,
                (_, _) => throw new IOException("synthetic read failure"));

            Assert.Null(write);
            Assert.Equal("Table voice_files could not be read from the game's archives: synthetic read failure", Assert.Single(errors));
        }

        [Fact]
        public void PreparedWriteReportsWriteFailure()
        {
            File.WriteAllBytes(DbPath, []);
            var errors = new List<string>();
            var write = ArchiveTables.PrepareArchiveTable("voice_files", DbPath, _directory.Path, errors.Add,
                (_, _) => _ => throw new IOException("synthetic write failure"));

            Assert.NotNull(write);
            Assert.False(write!());
            Assert.Equal("Table voice_files could not be written: synthetic write failure", Assert.Single(errors));
        }

        [Fact]
        public void SplitSeparatesTheArchiveTablesFromTheOnesTheEsmFills()
        {
            var (esm, archive) = ArchiveTables.Split(["statics", "voice_files", "keywords", "voice_files"]);

            Assert.Equal(["statics", "keywords"], esm);
            Assert.Equal(["voice_files"], archive);
        }

        [Fact]
        public void ANameThatIsNoArchiveTableStaysWithTheEsmSelectionToBeRejectedThere()
        {
            var (esm, archive) = ArchiveTables.Split(["Voice_Files", "nope"]);

            Assert.Equal(["Voice_Files", "nope"], esm);
            Assert.Empty(archive);
        }

        [Fact]
        public void TheVoiceFilesTableIsAnArchiveTable() =>
            Assert.Contains("voice_files", ArchiveTables.Names);

        [Fact]
        public void TheTableSelectionErrorListsTheArchiveTablesAsValid()
        {
            var error = Assert.Throws<TableSelectionException>(() => TableReloadPlan.Create([]));

            Assert.Contains("voice_files", error.Message);
        }

        [Fact]
        public void PreparingTheVoiceFilesTableReadsTheArchivesAndTouchesNoDatabaseUntilItIsWritten()
        {
            using var game = new Archives.ArchiveTempDir();
            game.Write("Fallout4 - Sounds.ba2", Archives.Ba2Builder.Gnrl([]));
            game.Write("Fallout4 - Startup.ba2", Archives.Ba2Builder.Gnrl([]));
            game.Write("Fallout4 - Voices.ba2", Archives.Ba2Builder.Gnrl([new Archives.Ba2File(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz", [1], false)]));
            File.WriteAllBytes(DbPath, []);

            var write = ArchiveTables.Prepare("voice_files", game.Path);

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DbPath, Pooling = false }.ToString());
            connection.Open();
            Assert.Null(connection.ExecuteScalar<string>("SELECT name FROM sqlite_master WHERE name = 'voice_files'"));
            connection.Close();

            write(DbPath);

            connection.Open();
            Assert.Equal(1, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM voice_files WHERE info = '0ABC12:Example0.esm'"));
        }
    }
}
