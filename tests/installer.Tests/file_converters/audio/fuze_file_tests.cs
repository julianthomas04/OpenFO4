using AssetConverter.Audio;
using Xunit;

namespace InstallerTests.Audio
{
    public sealed class FuzeFileTests
    {
        static readonly byte[] Payload = [.. "RIFF"u8, 8, 0, 0, 0, .. "XWMA"u8, 1, 2, 3, 4];

        static byte[] Fuze(byte[] lip, byte[] payload, uint version = 1, string magic = "FUZE", uint? declaredLip = null) =>
            [.. System.Text.Encoding.ASCII.GetBytes(magic), .. BitConverter.GetBytes(version), .. BitConverter.GetBytes(declaredLip ?? (uint)lip.Length), .. lip, .. payload];

        static InvalidDataException Rejected(byte[] content) => Assert.Throws<InvalidDataException>(() => FuzeFile.AudioOf(content));

        [Fact]
        public void TheAudioIsWhatFollowsTheLipBlock()
        {
            Assert.Equal(Payload, FuzeFile.AudioOf(Fuze([9, 9, 9, 9, 9], Payload)));
        }

        [Fact]
        public void AudioPayloadSkipsLipBlockThatStartsWithRiff()
        {
            Assert.Equal(Payload, FuzeFile.AudioOf(Fuze("RIFF"u8.ToArray(), Payload)));
        }

        [Fact]
        public void AnEmptyLipBlockLeavesTheWholeRestAsAudio()
        {
            Assert.Equal(Payload, FuzeFile.AudioOf(Fuze([], Payload)));
        }

        [Fact]
        public void AnEntryWithoutAFullHeaderIsRejected()
        {
            Assert.Contains("12-byte header", Rejected("FUZE"u8.ToArray()).Message);
        }

        [Fact]
        public void AnotherMagicIsRejected()
        {
            Assert.Contains("FUZE magic", Rejected(Fuze([], Payload, magic: "FUZX")).Message);
        }

        [Theory]
        [InlineData(0u)]
        [InlineData(2u)]
        public void AnotherVersionIsRejected(uint version)
        {
            Assert.Contains($"version {version}", Rejected(Fuze([], Payload, version)).Message);
        }

        [Fact]
        public void ALipBlockReachingPastTheEntryIsRejected()
        {
            Assert.Contains("lip block of 500 bytes", Rejected(Fuze([1, 2], Payload, declaredLip: 500)).Message);
        }

        [Fact]
        public void AnEntryThatEndsWithTheLipBlockIsRejected()
        {
            Assert.Contains("no audio follows", Rejected(Fuze([1, 2, 3], [])).Message);
        }

        [Fact]
        public void AnEntryCutOffInsideTheHeaderOrTheLipBlockIsRejected()
        {
            byte[] whole = Fuze([1, 2, 3, 4], Payload);

            Assert.Throws<InvalidDataException>(() => FuzeFile.AudioOf(whole[..11]));
            Assert.Throws<InvalidDataException>(() => FuzeFile.AudioOf(whole[..14]));
        }

        [Fact]
        public void AudioThatIsNotARiffFileIsRejected()
        {
            Assert.Contains("not a RIFF file", Rejected(Fuze([1], [1, 2, 3, 4, 5])).Message);
        }
    }
}
