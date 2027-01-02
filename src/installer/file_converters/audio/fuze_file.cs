using System.Buffers.Binary;

namespace AssetConverter.Audio
{
    /// <summary>
    /// The voice container of the game: a 12-byte header (<c>FUZE</c>, the version, the size of the lip block), the lip block, then the
    /// xWMA file to the end of the entry. Only the xWMA file is audio; the lip block is skipped.
    /// </summary>
    internal static class FuzeFile
    {
        private const int HeaderSize = 12;
        private const uint SupportedVersion = 1;

        /// <returns>The xWMA file of the container, as a copy of its bytes.</returns>
        /// <exception cref="InvalidDataException">The entry is too short, has another magic or version, its lip block reaches past the entry, no audio follows it, or the audio is not a RIFF file.</exception>
        public static byte[] AudioOf(byte[] content)
        {
            if (content.Length < HeaderSize)
                throw new InvalidDataException($"a FUZE file needs a {HeaderSize}-byte header but the entry has {content.Length} bytes");
            if (!content.AsSpan(0, 4).SequenceEqual("FUZE"u8))
                throw new InvalidDataException("the entry does not start with the FUZE magic");
            uint version = BinaryPrimitives.ReadUInt32LittleEndian(content.AsSpan(4, 4));
            if (version != SupportedVersion)
                throw new InvalidDataException($"FUZE version {version} is not supported, only version {SupportedVersion}");
            uint lipSize = BinaryPrimitives.ReadUInt32LittleEndian(content.AsSpan(8, 4));
            long audioStart = (long)HeaderSize + lipSize;
            if (audioStart > content.Length)
                throw new InvalidDataException($"the lip block of {lipSize} bytes reaches past the end of the {content.Length}-byte entry");
            if (audioStart == content.Length)
                throw new InvalidDataException("no audio follows the lip block");
            byte[] audio = content[(int)audioStart..];
            if (!audio.AsSpan().StartsWith("RIFF"u8))
                throw new InvalidDataException("the audio after the lip block is not a RIFF file");
            return audio;
        }
    }
}
