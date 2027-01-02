using AssetConverter;
using AssetConverter.Audio;
using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests.Audio
{
    public sealed class SoundFileLoopsTests : IDisposable
    {
        readonly TempDirectory _directory = new();
        string DbPath => Path.Combine(_directory.Path, "data.db");

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(DbPath);
            _directory.Dispose();
        }

        static AudioEntry Entry(string path, AudioContainer container = AudioContainer.Wav) =>
            new(path, AudioLayout.ToAudioKey(path), container);

        static byte[] LoopingWav(uint start, uint end, uint type = 0)
        {
            byte[] sampler = new byte[36 + 24];
            BitConverter.GetBytes(1u).CopyTo(sampler, 28);
            BitConverter.GetBytes(type).CopyTo(sampler, 36 + 4);
            BitConverter.GetBytes(start).CopyTo(sampler, 36 + 8);
            BitConverter.GetBytes(end).CopyTo(sampler, 36 + 12);
            byte[] format = new byte[16];
            BitConverter.GetBytes((ushort)1).CopyTo(format, 0);
            BitConverter.GetBytes((ushort)1).CopyTo(format, 2);
            BitConverter.GetBytes(44100u).CopyTo(format, 4);
            BitConverter.GetBytes((ushort)2).CopyTo(format, 12);
            byte[] body = [.. "WAVE"u8, .. Chunk("fmt ", format), .. Chunk("data", new byte[200]), .. Chunk("smpl", sampler)];
            return [.. "RIFF"u8, .. BitConverter.GetBytes((uint)body.Length), .. body];
        }

        static byte[] Chunk(string id, byte[] content) =>
            [.. System.Text.Encoding.ASCII.GetBytes(id), .. BitConverter.GetBytes((uint)content.Length), .. content];

        [Fact]
        public void AFileWithAnUnusableLoopGetsNoRowAndIsNamedWhileTheOthersKeepTheirs()
        {
            var scan = SoundFileLoops.Collect(
            [
                (Entry(@"Sound\FX\Good.wav"), () => LoopingWav(5, 50)),
                (Entry(@"Sound\FX\Backwards.wav"), () => LoopingWav(50, 5)),
                (Entry(@"Sound\FX\Pingpong.wav"), () => LoopingWav(5, 50, type: 1)),
                (Entry(@"Sound\FX\Plain.wav"), () => WavFile.Pcm(16)),
            ]);

            Assert.Equal([new SoundFileLoopRow("sound/fx/good.flac", 5, 50, 0, 44100)], scan.Rows);
            Assert.Collection(scan.Failures,
                failure => Assert.StartsWith(@"'Sound\FX\Backwards.wav':", failure),
                failure => Assert.StartsWith(@"'Sound\FX\Pingpong.wav':", failure));
        }

        [Fact]
        public void AnXwmEntryIsNeverReadAndTheRowsAreSortedByKey()
        {
            var scan = SoundFileLoops.Collect(
            [
                (Entry(@"Sound\FX\B.wav"), () => LoopingWav(0, 9)),
                (Entry(@"Sound\FX\Voice.xwm", AudioContainer.Xwma), () => throw new InvalidOperationException("an xWMA entry has no RIFF loop data to read")),
                (Entry(@"Sound\FX\A.wav"), () => LoopingWav(0, 9)),
            ]);

            Assert.Equal(["sound/fx/a.flac", "sound/fx/b.flac"], scan.Rows.Select(row => row.FileKey));
        }

        [Fact]
        public void TheTableIsReplacedNotAppended()
        {
            File.WriteAllBytes(DbPath, []);
            SoundFileLoops.WriteTable(DbPath, [new SoundFileLoopRow("sound/old.flac", 1, 2, 0, 48000)]);
            SoundFileLoops.WriteTable(DbPath, [new SoundFileLoopRow("sound/new.flac", 72000, 287295, 0, 48000)]);

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DbPath, Pooling = false }.ToString());
            connection.Open();
            var rows = connection.Query<(string FileKey, long Start, long End, long PlayCount, long Rate)>(
                "SELECT file_key, loop_start, loop_end, play_count, sample_rate FROM sound_file_loops").ToList();

            Assert.Equal([("sound/new.flac", 72000L, 287295L, 0L, 48000L)], rows);
        }

        [Fact]
        public void TheGameRunWritesTheRowsOfTheGoodFilesFromTheLaterArchiveThenFailsNamingTheBadOne()
        {
            using var game = new Archives.ArchiveTempDir();
            game.Write("Fallout4 - Sounds.ba2", Archives.Ba2Builder.Gnrl(
            [
                new Archives.Ba2File(@"Sound\fx\keep.wav", LoopingWav(1, 2), true),
                new Archives.Ba2File(@"Sound\fx\bad.wav", LoopingWav(9, 1), false),
                new Archives.Ba2File(@"Sound\fx\over.wav", LoopingWav(3, 4), false),
                new Archives.Ba2File(@"Sound\fx\boom.xwm", [1, 2, 3, 4], false),
            ]));
            game.Write("Fallout4 - Startup.ba2", Archives.Ba2Builder.Gnrl(
            [
                new Archives.Ba2File(@"Sound\FX\OVER.wav", LoopingWav(30, 40), false),
                new Archives.Ba2File(@"Sound\fx\also.wav", LoopingWav(0, 9), false),
            ]));
            game.Write("Fallout4 - Voices.ba2", Archives.Ba2Builder.Gnrl([]));
            File.WriteAllBytes(DbPath, []);

            var error = Assert.Throws<SoundFileLoopsException>(() => SoundFileLoops.RunOnGame(DbPath, game.Path));

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DbPath, Pooling = false }.ToString());
            connection.Open();
            var rows = connection.Query<(string FileKey, long Start, long End)>("SELECT file_key, loop_start, loop_end FROM sound_file_loops ORDER BY file_key").ToList();
            Assert.Equal([("sound/fx/also.flac", 0L, 9L), ("sound/fx/keep.flac", 1L, 2L), ("sound/fx/over.flac", 30L, 40L)], rows);
            Assert.Equal([@"'Sound\fx\bad.wav': smpl loop starts at frame 9, after its end at frame 1"], error.Failures);
        }

        [Fact]
        public void TheConversionNeverChangesTheSampleRateOrTheChannelsSoFramePositionsHoldForTheFlac()
        {
            foreach (var container in new[] { AudioContainer.Wav, AudioContainer.Xwma })
            {
                string[] arguments = [.. FlacEncoding.Arguments(container, container == AudioContainer.Wav ? WavFile.Pcm(16) : [1], "out.flac.tmp")];

                Assert.DoesNotContain(arguments, argument => argument is "-ar" or "-ac" or "-af" or "-filter:a" or "-ss" or "-t" or "-to");
            }
        }
    }
}
