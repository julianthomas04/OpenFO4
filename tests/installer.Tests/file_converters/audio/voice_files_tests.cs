using AssetConverter;
using AssetConverter.Audio;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests.Audio
{
    public sealed class VoiceFilesTests : IDisposable
    {
        readonly TempDirectory _directory = new();
        string DbPath => Path.Combine(_directory.Path, "data.db");

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(DbPath);
            _directory.Dispose();
        }

        static AudioEntry Entry(string path) => new(path, AudioLayout.ToAudioKey(path), AudioLayout.ContainerOf(path));

        static VoiceFileScan Collect(params string[] paths) => VoiceFiles.Collect(paths.Select(Entry));

        [Fact]
        public void SchemaAllowsTwoResponsesOfOneInfo()
        {
            File.WriteAllBytes(DbPath, []);
            VoiceFiles.WriteTable(DbPath, []);
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DbPath, Pooling = false }.ToString());
            connection.Open();

            var error = Record.Exception(() =>
            {
                connection.Execute("INSERT INTO voice_files (info, voice_type, response_number, file_key) VALUES (@Info, @VoiceType, @ResponseNumber, @FileKey)",
                    new VoiceFileRow("ABC123:Example.esm", "ExampleVoice", 1, "sound/voice/one.flac"));
                connection.Execute("INSERT INTO voice_files (info, voice_type, response_number, file_key) VALUES (@Info, @VoiceType, @ResponseNumber, @FileKey)",
                    new VoiceFileRow("ABC123:Example.esm", "ExampleVoice", 2, "sound/voice/two.flac"));
            });

            Assert.Null(error);
            Assert.Equal(2, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM voice_files"));
        }

        [Fact]
        public void ALineNameGivesTheInfoWithoutTheLoadOrderByteTheVoiceTypeAndTheResponse()
        {
            var scan = Collect(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz");

            Assert.Equal([new VoiceFileRow("0ABC12:Example0.esm", "Sample123Tone", 1, "sound/voice/example0.esm/sample123tone/000abc12_1.flac")], scan.Rows);
            Assert.Equal(0, scan.UnmatchedCount);
        }

        [Fact]
        public void LowerCaseHexAndAHigherResponseNumberAreLines()
        {
            var scan = Collect(@"Sound\Voice\Example0.esm\ExampleTowerAnnounceTone\00abcde2_150.fuz");

            Assert.Equal([new VoiceFileRow("ABCDE2:Example0.esm", "ExampleTowerAnnounceTone", 150, "sound/voice/example0.esm/exampletowerannouncetone/00abcde2_150.flac")], scan.Rows);
        }

        [Theory]
        [InlineData(@"Sound\Voice\Example0.esm\RobotTestUnit\UnitLabel.fuz")]
        [InlineData(@"Sound\Voice\Example0.esm\EvenTestVoice\000ABCDE.fuz")]
        [InlineData(@"Sound\Voice\Example0.esm\EvenTestVoice\000ABCDE_1 (2).fuz")]
        [InlineData(@"Sound\Voice\Example0.esm\Sample123Tone\0ABC123_1.fuz")]
        [InlineData(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_ALT01.fuz")]
        [InlineData(@"Sound\Voice\Example0.esm\Sample123Tone\010ABC12_1.fuz")]
        [InlineData(@"Sound\Voice\1-sample\0001 Announcer_ExampleSet.fuz")]
        [InlineData(@"Sound\Voice\Unsorted\000ABC12_1.fuz")]
        public void ANameThatIsNoLineIsCountedAndGetsNoRow(string path)
        {
            var scan = Collect(path, @"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz");

            Assert.Equal(["0ABC12:Example0.esm"], scan.Rows.Select(row => row.Info));
            Assert.Equal(1, scan.UnmatchedCount);
        }

        [Fact]
        public void OnlyVoiceContainersAreConsidered()
        {
            var scan = Collect(@"Sound\fx\a.xwm", @"Sound\fx\b.wav");

            Assert.Empty(scan.Rows);
            Assert.Equal(0, scan.UnmatchedCount);
        }

        [Fact]
        public void TheResponsesOfOneLineAreRowsOfTheirOwn()
        {
            var scan = Collect(
                @"Sound\Voice\Example0.esm\ExampleMale\000ABC12_2.fuz",
                @"Sound\Voice\Example0.esm\ExampleMale\000ABC12_1.fuz",
                @"Sound\Voice\Example0.esm\ExampleFemale\000ABC12_1.fuz");

            Assert.Equal(
                [("ExampleFemale", 1), ("ExampleMale", 1), ("ExampleMale", 2)],
                scan.Rows.Select(row => (row.VoiceType, row.ResponseNumber)));
        }

        [Fact]
        public void TwoEntriesOfTheSameResponseFailNamingBoth()
        {
            var error = Assert.Throws<VoiceFilesException>(() => Collect(
                @"Sound\Voice\Example0.esm\ExampleMale\000ABC12_1.fuz",
                @"Sound\Voice\Example0.esm\ExampleMale\000ABC12_01.fuz"));

            Assert.Contains("response 1 of 0ABC12:Example0.esm for voice type ExampleMale", error.Message);
            Assert.Contains("000abc12_1.flac", error.Message);
            Assert.Contains("000abc12_01.flac", error.Message);
        }

        [Fact]
        public void TheTableIsReplacedNotAppended()
        {
            File.WriteAllBytes(DbPath, []);
            VoiceFiles.WriteTable(DbPath, [new VoiceFileRow("000001:Example0.esm", "Old", 1, "sound/voice/old.flac")]);
            VoiceFiles.WriteTable(DbPath, [new VoiceFileRow("0ABC12:Example0.esm", "Sample123Tone", 1, "sound/voice/new.flac")]);

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DbPath, Pooling = false }.ToString());
            connection.Open();
            var rows = connection.Query<(string Info, string VoiceType, long Response, string FileKey)>("SELECT info, voice_type, response_number, file_key FROM voice_files").ToList();

            Assert.Equal([("0ABC12:Example0.esm", "Sample123Tone", 1L, "sound/voice/new.flac")], rows);
        }

        [Fact]
        public void TheGameRunWritesTheRowsOfTheVoicesArchiveAndCountsTheOtherVoiceFiles()
        {
            using var game = new Archives.ArchiveTempDir();
            game.Write("Fallout4 - Sounds.ba2", Archives.Ba2Builder.Gnrl([new Archives.Ba2File(@"Sound\fx\a.xwm", [1, 2], false)]));
            game.Write("Fallout4 - Startup.ba2", Archives.Ba2Builder.Gnrl([]));
            game.Write("Fallout4 - Voices.ba2", Archives.Ba2Builder.Gnrl(
            [
                new Archives.Ba2File(@"Sound\Voice\Example0.esm\Sample123Tone\000ABC12_1.fuz", [1], false),
                new Archives.Ba2File(@"Sound\Voice\Example0.esm\RobotTestUnit\UnitLabel.fuz", [2], false),
            ]));
            File.WriteAllBytes(DbPath, []);

            int written = VoiceFiles.RunOnGame(DbPath, game.Path);

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DbPath, Pooling = false }.ToString());
            connection.Open();
            Assert.Equal(1, written);
            Assert.Equal("sound/voice/example0.esm/sample123tone/000abc12_1.flac", connection.ExecuteScalar<string>("SELECT file_key FROM voice_files WHERE info = '0ABC12:Example0.esm'"));
        }
    }
}
