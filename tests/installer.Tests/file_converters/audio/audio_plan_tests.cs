using AssetConverter.Audio;
using InstallerTests.Archives;
using Xunit;

namespace InstallerTests.Audio
{
    public sealed class GameAudioArchivesTests
    {
        [Fact]
        public void LockedArchiveProducesConversionError()
        {
            using var dir = new ArchiveTempDir();
            foreach (string name in AudioLayout.Archives)
                dir.Write(name, Ba2Builder.Gnrl([]));
            using var locked = new FileStream(Path.Combine(dir.Path, AudioLayout.Archives[0]), FileMode.Open, FileAccess.Read, FileShare.None);

            var error = Assert.Throws<AudioConversionException>(() => GameAudioArchives.Open(dir.Path));

            Assert.IsAssignableFrom<IOException>(error.InnerException);
        }

        [Fact]
        public void DisposeReleasesArchiveHandles()
        {
            using var dir = new ArchiveTempDir();
            foreach (string name in AudioLayout.Archives)
                dir.Write(name, Ba2Builder.Gnrl([]));
            var game = GameAudioArchives.Open(dir.Path);
            var archives = game.Archives.ToArray();
            try
            {
                game.Dispose();
                var error = Record.Exception(() =>
                {
                    foreach (string name in AudioLayout.Archives)
                    {
                        using var file = new FileStream(Path.Combine(dir.Path, name), FileMode.Open, FileAccess.Read, FileShare.None);
                    }
                });
                Assert.Null(error);
            }
            finally
            {
                foreach (var archive in archives) archive.Close();
            }
        }

        [Fact]
        public void SourcesFollowArchiveOffsets()
        {
            const string first = @"Sound\fx\alpha.wav";
            const string second = @"Sound\fx\beta.wav";
            using var dir = new ArchiveTempDir();
            var archive = dir.OpenBa2("sample.ba2", Ba2Builder.Gnrl(
            [
                new Ba2File(first, [1, 2], false),
                new Ba2File(second, [3, 4], false),
            ]));
            AudioEntry[] entries =
            [
                new(second, AudioLayout.ToAudioKey(second), AudioContainer.Wav),
                new(first, AudioLayout.ToAudioKey(first), AudioContainer.Wav),
            ];

            var sources = GameAudioArchives.Sources(archive, entries).ToArray();

            Assert.Equal(new[] { first, second }, sources.Select(source => source.Entry.Path));
            Assert.True(sources[0].Source.Offset < sources[1].Source.Offset);
        }
    }

    public sealed class AudioPlanTests
    {
        private static IReadOnlyList<IReadOnlyList<AudioEntry>> Plan(params string[][] archives) =>
            AudioPlan.Build([.. archives.Select(paths => (IEnumerable<string>)paths)]);

        private static string[] Paths(IReadOnlyList<AudioEntry> entries) => [.. entries.Select(entry => entry.Path).Order(StringComparer.Ordinal)];

        [Fact]
        public void EachArchiveConvertsItsOwnSoundAndMusicEntries()
        {
            var plan = Plan([@"Sound\fx\a.xwm", @"Strings\x.strings", @"Music\m.wav"], [@"Sound\fx\b.wav"]);

            Assert.Equal([@"Music\m.wav", @"Sound\fx\a.xwm"], Paths(plan[0]));
            Assert.Equal([@"Sound\fx\b.wav"], Paths(plan[1]));
            Assert.Equal(new AudioEntry(@"Music\m.wav", "music/m.flac", AudioContainer.Wav), plan[0].Single(entry => entry.Path == @"Music\m.wav"));
        }

        [Fact]
        public void VoiceFilesAreConvertedWithTheirOwnContainer()
        {
            string original = @"Sound\voice\fallout4.esm\npc\line.fuz";
            string invented = @"Sound\voice\example0.esm\npc\line.fuz";
            var plan = Plan([original, invented, @"Sound\fx\a.xwm"]);

            Assert.Equal([@"Sound\fx\a.xwm", invented, original], Paths(plan[0]));
            Assert.Equal(
                new AudioEntry(invented, "sound/voice/example0.esm/npc/line.flac", AudioContainer.Fuze),
                plan[0].Single(entry => entry.Path == invented));
        }

        [Fact]
        public void APathInSeveralArchivesIsConvertedOnlyByTheLastOne()
        {
            var plan = Plan([@"Music\Special\MUS_MainTheme.xwm", @"Sound\a.xwm"], [@"music\special\mus_maintheme.XWM"]);

            Assert.Equal([@"Sound\a.xwm"], Paths(plan[0]));
            Assert.Equal([@"music\special\mus_maintheme.XWM"], Paths(plan[1]));
        }

        [Fact]
        public void APathListedTwiceInOneArchiveIsConvertedOnce()
        {
            var plan = Plan([@"Sound\a.xwm", "Sound/A.xwm"]);

            Assert.Single(plan[0]);
        }

        [Fact]
        public void TwoDifferentSourcesForOneOutputFailAndTheMessageNamesBoth()
        {
            var error = Assert.Throws<AudioConversionException>(() => Plan([@"Sound\fx\boom.wav", @"Sound\fx\boom.xwm"]));

            Assert.Contains(@"'Sound\fx\boom.wav'", error.Message, StringComparison.Ordinal);
            Assert.Contains(@"'Sound\fx\boom.xwm'", error.Message, StringComparison.Ordinal);
            Assert.Contains("audio/sound/fx/boom.flac", error.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void TwoSourcesForOneOutputFailAcrossArchivesToo()
        {
            Assert.Throws<AudioConversionException>(() => Plan([@"Sound\fx\boom.wav"], [@"SOUND\FX\BOOM.XWM"]));
        }

        [Fact]
        public void AnEntryThatIsNeitherXwmNorWavFailsTheWholePlan()
        {
            var error = Assert.Throws<AudioConversionException>(() => Plan([@"Sound\fx\a.xwm", @"Sound\fx\notes.txt"]));

            Assert.Contains("notes.txt", error.Message, StringComparison.Ordinal);
        }
    }
}
