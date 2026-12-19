using System.Text;
using AssetConverter.Audio;
using Xunit;

namespace InstallerTests.Audio
{
    public sealed class WavLoopsTests
    {
        const int Frames = 100;
        const int SampleRate = 22050;

        sealed record Loop(uint Type = 0, uint Start = 10, uint End = 99, uint PlayCount = 0, uint Fraction = 0);

        static byte[] Wav(IEnumerable<(string Id, byte[] Body)> chunks)
        {
            using var body = new MemoryStream();
            using var writer = new BinaryWriter(body, Encoding.ASCII);
            writer.Write("WAVE"u8);
            foreach (var (id, content) in chunks)
            {
                writer.Write(Encoding.ASCII.GetBytes(id));
                writer.Write((uint)content.Length);
                writer.Write(content);
                if (content.Length % 2 == 1) writer.Write((byte)0);
            }
            return [.. "RIFF"u8, .. BitConverter.GetBytes((uint)body.Length), .. body.ToArray()];
        }

        static byte[] Format(uint sampleRate = SampleRate, ushort blockAlign = 4, ushort tag = 1)
        {
            using var stream = new MemoryStream();
            using var writer = new BinaryWriter(stream);
            writer.Write(tag);
            writer.Write((ushort)2);
            writer.Write(sampleRate);
            writer.Write(sampleRate * blockAlign);
            writer.Write(blockAlign);
            writer.Write((ushort)16);
            return stream.ToArray();
        }

        static byte[] Data(int frames = Frames) => new byte[frames * 4];

        static byte[] Sampler(params Loop[] loops)
        {
            using var stream = new MemoryStream();
            using var writer = new BinaryWriter(stream);
            writer.Write(new byte[28]);
            writer.Write((uint)loops.Length);
            writer.Write(0u);
            foreach (var loop in loops)
            {
                writer.Write(0u);
                writer.Write(loop.Type);
                writer.Write(loop.Start);
                writer.Write(loop.End);
                writer.Write(loop.Fraction);
                writer.Write(loop.PlayCount);
            }
            return stream.ToArray();
        }

        static byte[] WithLoop(Loop loop, int frames = Frames) =>
            Wav([("fmt ", Format()), ("data", Data(frames)), ("smpl", Sampler(loop))]);

        static InvalidDataException Rejected(byte[] wav) => Assert.Throws<InvalidDataException>(() => WavLoops.Read(wav));

        [Fact]
        public void ASamplerAfterTheDataGivesTheLoopWithTheFilesOwnSampleRate()
        {
            var loop = WavLoops.Read(WithLoop(new Loop(Start: 10, End: 99, PlayCount: 3)));

            Assert.Equal(new WavLoop(10, 99, 3, SampleRate), loop);
        }

        [Fact]
        public void ASamplerBeforeTheDataGivesTheSameLoop()
        {
            var loop = WavLoops.Read(Wav([("smpl", Sampler(new Loop())), ("fmt ", Format()), ("data", Data())]));

            Assert.Equal(new WavLoop(10, 99, 0, SampleRate), loop);
        }

        [Fact]
        public void AWholeFileLoopIsALoopLikeAnyOther()
        {
            Assert.Equal(new WavLoop(0, Frames - 1, 0, SampleRate), WavLoops.Read(WithLoop(new Loop(Start: 0, End: Frames - 1))));
        }

        [Fact]
        public void AFileWithoutASamplerHasNoLoop()
        {
            Assert.Null(WavLoops.Read(Wav([("fmt ", Format()), ("data", Data())])));
        }

        [Fact]
        public void ASamplerWithoutLoopsIsNoLoopEvenWithoutFormatOrData()
        {
            Assert.Null(WavLoops.Read(Wav([("smpl", Sampler())])));
        }

        [Fact]
        public void OddChunkSizesAndTheirPadBytesAreWalked()
        {
            byte[] odd = new byte[7];
            var loop = WavLoops.Read(Wav([("JUNK", odd), ("fmt ", Format()), ("LIST", odd), ("data", Data()), ("cue ", odd), ("smpl", Sampler(new Loop())), ("CDif", odd)]));

            Assert.Equal(new WavLoop(10, 99, 0, SampleRate), loop);
        }

        [Fact]
        public void TheFrameCountComesFromTheBlockSizeNotTheChannelCount()
        {
            byte[] format = Format(blockAlign: 8);

            Assert.NotNull(WavLoops.Read(Wav([("fmt ", format), ("data", Data(Frames * 2)), ("smpl", Sampler(new Loop(End: 99)))])));
            Assert.Contains("beyond", Rejected(Wav([("fmt ", format), ("data", Data(Frames * 2)), ("smpl", Sampler(new Loop(End: 100)))])).Message);
        }

        [Fact]
        public void MoreThanOneLoopIsRejected()
        {
            var error = Rejected(Wav([("fmt ", Format()), ("data", Data()), ("smpl", Sampler(new Loop(), new Loop(Start: 20)))]));

            Assert.Contains("2 loops", error.Message);
        }

        [Theory]
        [InlineData(1u)]
        [InlineData(2u)]
        public void ALoopTypeOtherThanForwardIsRejected(uint type)
        {
            Assert.Contains($"type {type}", Rejected(WithLoop(new Loop(Type: type))).Message);
        }

        [Fact]
        public void ALoopEndingBeyondTheSampleDataIsRejected()
        {
            Assert.Contains("beyond the 100 frames", Rejected(WithLoop(new Loop(End: Frames))).Message);
        }

        [Fact]
        public void ALoopStartingAfterItsEndIsRejected()
        {
            Assert.Contains("after its end", Rejected(WithLoop(new Loop(Start: 50, End: 49))).Message);
        }

        [Fact]
        public void ALoopWithoutSampleDataIsRejected()
        {
            Assert.Contains("no fmt or no data", Rejected(Wav([("fmt ", Format()), ("smpl", Sampler(new Loop()))])).Message);
        }

        [Fact]
        public void ATruncatedSamplerIsRejected()
        {
            byte[] cut = Wav([("fmt ", Format()), ("data", Data()), ("smpl", Sampler(new Loop())[..40])]);

            Assert.Contains("too short for its loop record", Rejected(cut).Message);
        }

        [Fact]
        public void ALoopRecordOneByteShortIsRejectedAndAWholeOneIsRead()
        {
            Assert.Contains("too short", Rejected(Wav([("fmt ", Format()), ("data", Data()), ("smpl", Sampler(new Loop())[..59])])).Message);
            Assert.NotNull(WavLoops.Read(Wav([("fmt ", Format()), ("data", Data()), ("smpl", Sampler(new Loop())[..60])])));
        }

        [Fact]
        public void ASamplerShorterThanItsHeaderIsRejected()
        {
            Assert.Contains("shorter than its 36-byte header", Rejected(Wav([("fmt ", Format()), ("data", Data()), ("smpl", new byte[20])])).Message);
        }

        [Fact]
        public void ALoopThatStartsWhereItEndsIsALoop()
        {
            Assert.Equal(new WavLoop(40, 40, 0, SampleRate), WavLoops.Read(WithLoop(new Loop(Start: 40, End: 40))));
        }

        [Fact]
        public void AChunkCutOffByTheEndOfTheFileIsRejectedNamingDeclaredAndPresentSize()
        {
            byte[] whole = Wav([("fmt ", Format()), ("smpl", Sampler(new Loop())), ("data", Data())]);

            string message = Rejected(whole[..^10]).Message;

            Assert.Contains("'data' chunk", message);
            Assert.Contains("declares 400 bytes but 390 are present", message);
        }

        [Fact]
        public void ADataChunkDeclaredAsTheStreamingSentinelIsRejected()
        {
            byte[] streaming = Wav([("fmt ", Format()), ("data", Data()), ("smpl", Sampler(new Loop()))]);
            int dataSize = Array.IndexOf(streaming, (byte)'d') + 4;
            BitConverter.GetBytes(uint.MaxValue).CopyTo(streaming, dataSize);

            Assert.Contains("declares 4294967295 bytes", Rejected(streaming).Message);
        }

        [Fact]
        public void ADataChunkCutOffInAFileWithoutALoopIsRejectedToo()
        {
            Assert.Contains("'data' chunk", Rejected(Wav([("fmt ", Format()), ("data", Data())])[..^1]).Message);
        }

        [Fact]
        public void AnUnpaddedOddChunkBeforeTheSamplerIsRejectedInsteadOfLosingTheLoop()
        {
            byte[] wav = WithLoop(new Loop());
            byte[] unpadded = [.. wav[..12], .. "JUNK"u8, .. BitConverter.GetBytes(3u), 1, 2, 3, .. wav[12..]];

            Assert.NotNull(WavLoops.Read(wav));
            Assert.Throws<InvalidDataException>(() => WavLoops.Read(unpadded));
        }

        [Fact]
        public void BytesAfterTheLastChunkAreRejected()
        {
            Assert.Contains("stray byte", Rejected([.. WithLoop(new Loop()), 0, 0, 0]).Message);
        }

        [Fact]
        public void ALastOddChunkWithoutItsPadByteIsAccepted()
        {
            byte[] withoutPad = [.. WithLoop(new Loop()), .. "JUNK"u8, .. BitConverter.GetBytes(1u), 7];

            Assert.NotNull(WavLoops.Read(withoutPad));
        }

        [Theory]
        [InlineData("smpl")]
        [InlineData("fmt ")]
        [InlineData("data")]
        public void ARepeatedChunkIsRejected(string id)
        {
            var chunks = new Dictionary<string, byte[]> { ["fmt "] = Format(), ["data"] = Data(), ["smpl"] = Sampler(new Loop()) };

            Assert.Contains($"more than one '{id}' chunk", Rejected(Wav([.. chunks.Select(chunk => (chunk.Key, chunk.Value)), (id, chunks[id])])).Message);
        }

        [Theory]
        [InlineData((ushort)1)]
        [InlineData((ushort)3)]
        [InlineData((ushort)0xFFFE)]
        public void PcmFloatAndExtensibleFormatsAreRead(ushort tag)
        {
            Assert.NotNull(WavLoops.Read(Wav([("fmt ", Format(tag: tag)), ("data", Data()), ("smpl", Sampler(new Loop()))])));
        }

        [Theory]
        [InlineData((ushort)2)]
        [InlineData((ushort)0x55)]
        public void AnotherFormatTagIsRejectedEvenWithoutALoop(ushort tag)
        {
            Assert.Contains($"tag {tag}", Rejected(Wav([("fmt ", Format(tag: tag)), ("data", Data())])).Message);
        }

        [Fact]
        public void ATruncatedFormatChunkIsRejectedEvenWithoutALoop()
        {
            Assert.Contains("shorter than 16", Rejected(Wav([("fmt ", Format()[..10]), ("data", Data())])).Message);
        }

        [Fact]
        public void ALoopWithAFractionIsRejected()
        {
            Assert.Contains("fraction (7)", Rejected(WithLoop(new Loop(Fraction: 7))).Message);
        }

        [Fact]
        public void ABytesSequenceThatIsNoWaveFileIsRejected()
        {
            Assert.Contains("not a RIFF WAVE", Rejected("RIFX0000WAVE"u8.ToArray()).Message);
        }
    }
}
