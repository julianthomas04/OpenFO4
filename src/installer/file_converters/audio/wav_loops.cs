using System.Buffers.Binary;

namespace AssetConverter.Audio
{
    /// <summary>The one loop of a WAV's <c>smpl</c> chunk: frame positions at the file's own sample rate, <paramref name="End"/> inclusive as the chunk spells it.</summary>
    /// <param name="PlayCount">How often the loop plays; 0 is endless.</param>
    internal sealed record WavLoop(long Start, long End, long PlayCount, long SampleRate);

    /// <summary>
    /// Reads the loop points of a RIFF WAVE file from its <c>smpl</c> chunk by walking the chunks, wherever the chunk sits (the game's
    /// files carry it after <c>data</c>). A file must be well formed as a whole: every chunk lies inside the file, <c>fmt </c>, <c>data</c>
    /// and <c>smpl</c> occur at most once, and the sample format is PCM, IEEE float or EXTENSIBLE. Of the loop data only the shape the game
    /// uses is accepted: no <c>smpl</c> chunk, or one without loops, means no loop; a single forward loop with no fraction inside the
    /// sample data is a loop; everything else is an error.
    /// </summary>
    internal static class WavLoops
    {
        private const int RiffHeaderSize = 12;
        private const int ChunkHeaderSize = 8;
        private const int FmtTagOffset = 0;
        private const int FmtSampleRateOffset = 4;
        private const int FmtBlockAlignOffset = 12;
        private const int FmtMinimumSize = 16;
        private const int SmplLoopCountOffset = 28;
        private const int SmplHeaderSize = 36;
        private const int SmplLoopSize = 24;
        private const int LoopTypeOffset = 4;
        private const int LoopStartOffset = 8;
        private const int LoopEndOffset = 12;
        private const int LoopFractionOffset = 16;
        private const int LoopPlayCountOffset = 20;
        private const uint ForwardLoop = 0;
        private const ushort PcmTag = 1;
        private const ushort FloatTag = 3;
        private const ushort ExtensibleTag = 0xFFFE;

        private readonly record struct Chunk(int Body, int Size);

        private sealed record Chunks(Chunk? Format, Chunk? Data, Chunk? Sampler);

        /// <returns>The loop, or null when the file has no <c>smpl</c> chunk or the chunk lists no loop.</returns>
        /// <exception cref="InvalidDataException">Not a well formed WAVE file, or the loop data is outside the shape the game uses.</exception>
        public static WavLoop? Read(ReadOnlySpan<byte> wav)
        {
            if (wav.Length < RiffHeaderSize || !wav[..4].SequenceEqual("RIFF"u8) || !wav.Slice(8, 4).SequenceEqual("WAVE"u8))
                throw new InvalidDataException("not a RIFF WAVE file");

            var chunks = Walk(wav);
            if (chunks.Format is { } format) RequireKnownFormat(wav, format);
            return chunks.Sampler is { } sampler ? ReadLoop(wav, sampler, chunks.Format, chunks.Data) : null;
        }

        private static Chunks Walk(ReadOnlySpan<byte> wav)
        {
            Chunk? format = null, data = null, sampler = null;
            int position = RiffHeaderSize;
            while (position < wav.Length)
            {
                if (position + ChunkHeaderSize > wav.Length)
                    throw new InvalidDataException($"{wav.Length - position} stray byte(s) after the last chunk, at offset {position}");
                ReadOnlySpan<byte> id = wav.Slice(position, 4);
                uint declared = BinaryPrimitives.ReadUInt32LittleEndian(wav.Slice(position + 4, 4));
                int body = position + ChunkHeaderSize;
                long present = wav.Length - body;
                if (declared > present)
                    throw new InvalidDataException($"the '{System.Text.Encoding.ASCII.GetString(id)}' chunk at offset {position} declares {declared} bytes but {present} are present");

                var chunk = new Chunk(body, (int)declared);
                if (id.SequenceEqual("fmt "u8)) Place(ref format, chunk, "fmt ");
                else if (id.SequenceEqual("data"u8)) Place(ref data, chunk, "data");
                else if (id.SequenceEqual("smpl"u8)) Place(ref sampler, chunk, "smpl");

                position = (int)Math.Min((long)body + declared + (declared & 1), wav.Length);
            }
            return new Chunks(format, data, sampler);
        }

        private static void Place(ref Chunk? slot, Chunk chunk, string id) =>
            slot = slot is null ? chunk : throw new InvalidDataException($"more than one '{id}' chunk");

        private static void RequireKnownFormat(ReadOnlySpan<byte> wav, Chunk format)
        {
            if (format.Size < FmtMinimumSize)
                throw new InvalidDataException($"the fmt chunk is {format.Size} bytes, shorter than {FmtMinimumSize}");
            ushort tag = BinaryPrimitives.ReadUInt16LittleEndian(wav.Slice(format.Body + FmtTagOffset, 2));
            if (tag is not (PcmTag or FloatTag or ExtensibleTag))
                throw new InvalidDataException($"sample format tag {tag} is none of PCM, IEEE float and EXTENSIBLE");
        }

        private static WavLoop? ReadLoop(ReadOnlySpan<byte> wav, Chunk sampler, Chunk? format, Chunk? data)
        {
            if (sampler.Size < SmplHeaderSize)
                throw new InvalidDataException($"the smpl chunk is {sampler.Size} bytes, shorter than its {SmplHeaderSize}-byte header");
            uint loops = BinaryPrimitives.ReadUInt32LittleEndian(wav.Slice(sampler.Body + SmplLoopCountOffset, 4));
            if (loops == 0) return null;
            if (loops > 1) throw new InvalidDataException($"smpl chunk lists {loops} loops, only one is supported");
            if (sampler.Size < SmplHeaderSize + SmplLoopSize)
                throw new InvalidDataException($"the smpl chunk is {sampler.Size} bytes, too short for its loop record");

            int loop = sampler.Body + SmplHeaderSize;
            uint type = BinaryPrimitives.ReadUInt32LittleEndian(wav.Slice(loop + LoopTypeOffset, 4));
            if (type != ForwardLoop)
                throw new InvalidDataException($"smpl loop type {type} is not a forward loop");
            uint fraction = BinaryPrimitives.ReadUInt32LittleEndian(wav.Slice(loop + LoopFractionOffset, 4));
            if (fraction != 0)
                throw new InvalidDataException($"smpl loop has a nonzero fraction ({fraction}), only whole frames are supported");
            uint start = BinaryPrimitives.ReadUInt32LittleEndian(wav.Slice(loop + LoopStartOffset, 4));
            uint end = BinaryPrimitives.ReadUInt32LittleEndian(wav.Slice(loop + LoopEndOffset, 4));
            if (start > end)
                throw new InvalidDataException($"smpl loop starts at frame {start}, after its end at frame {end}");

            var (sampleRate, frames) = ReadExtent(wav, format, data);
            if (end >= frames)
                throw new InvalidDataException($"smpl loop ends at frame {end}, beyond the {frames} frames of sample data");
            return new WavLoop(start, end, BinaryPrimitives.ReadUInt32LittleEndian(wav.Slice(loop + LoopPlayCountOffset, 4)), sampleRate);
        }

        private static (uint SampleRate, long Frames) ReadExtent(ReadOnlySpan<byte> wav, Chunk? format, Chunk? data)
        {
            if (format is not { } fmt || data is not { } samples)
                throw new InvalidDataException("the file has a smpl loop but no fmt or no data chunk");
            uint sampleRate = BinaryPrimitives.ReadUInt32LittleEndian(wav.Slice(fmt.Body + FmtSampleRateOffset, 4));
            ushort blockAlign = BinaryPrimitives.ReadUInt16LittleEndian(wav.Slice(fmt.Body + FmtBlockAlignOffset, 2));
            if (blockAlign == 0)
                throw new InvalidDataException("the fmt chunk has a block size of 0");
            return (sampleRate, samples.Size / blockAlign);
        }
    }
}
