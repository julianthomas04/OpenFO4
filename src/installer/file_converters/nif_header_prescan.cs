using System.Text;

namespace AssetConverter
{
    /// <summary>
    /// Walks the header of a Fallout 4 NIF before NiflySharp reads it and checks every count in it against what the file can hold, because
    /// the reader allocates and loops by those counts: a damaged one makes it throw from deep inside, run for minutes or exhaust memory.
    /// Layout (niftools nif.xml structs Header, BSStreamHeader and ExportString; Gamebryo 20.2.0.7, Bethesda stream 130): version line, version, endianness, user version, block count, stream
    /// version, four short strings, block type names, block type index and size of every block, header strings, groups.
    /// </summary>
    internal static class NifHeaderPrescan
    {
        private const string VersionLine = "Gamebryo File Format, Version 20.2.0.7";
        private const uint FileVersion = 0x14020007;
        private const uint Fallout4StreamVersion = 130;
        private const int MaxVersionLineLength = 64;
        private const int ShortStringCount = 4;

        /// <returns>The number of header strings, for checking string indices; the stream is left where it was.</returns>
        /// <exception cref="NifBehaviorGraphException">The header is not a Fallout 4 header, or a count in it exceeds what the file holds.</exception>
        /// <exception cref="EndOfStreamException">The file ends inside the walked part of the header.</exception>
        public static int Check(Stream stream)
        {
            long start = stream.Position;
            using var reader = new BinaryReader(stream, Encoding.Latin1, leaveOpen: true);
            try
            {
                RequireFallout4Header(reader);
                uint blockCount = reader.ReadUInt32();
                RequireStreamVersion(reader);
                RequireRoom(stream, blockCount, sizeof(ushort) + sizeof(uint), "block count");

                for (int i = 0; i < ShortStringCount; i++)
                    Skip(stream, reader.ReadByte(), "header string");

                ushort typeCount = reader.ReadUInt16();
                for (int i = 0; i < typeCount; i++)
                    Skip(stream, reader.ReadUInt32(), "block type name");

                for (uint block = 0; block < blockCount; block++)
                    if (reader.ReadUInt16() >= typeCount) throw new NifBehaviorGraphException($"block {block} names a block type that does not exist");
                long blockBytes = 0;
                for (uint block = 0; block < blockCount; block++)
                    blockBytes += reader.ReadUInt32();

                uint stringCount = reader.ReadUInt32();
                reader.ReadUInt32();
                RequireRoom(stream, stringCount, sizeof(uint), "header string count");
                for (uint i = 0; i < stringCount; i++)
                    Skip(stream, reader.ReadUInt32(), "header string");

                uint groupCount = reader.ReadUInt32();
                RequireRoom(stream, groupCount, sizeof(uint), "group count");
                Skip(stream, (long)groupCount * sizeof(uint), "groups");

                if (blockBytes > stream.Length - stream.Position)
                    throw new NifBehaviorGraphException($"the blocks claim {blockBytes} bytes but only {stream.Length - stream.Position} follow the header");
                return checked((int)stringCount);
            }
            finally
            {
                stream.Position = start;
            }
        }

        private static void RequireFallout4Header(BinaryReader reader)
        {
            var line = new StringBuilder();
            for (int read = reader.ReadByte(); read != '\n'; read = reader.ReadByte())
            {
                if (line.Length >= MaxVersionLineLength) throw new NifBehaviorGraphException("no NIF version line");
                line.Append((char)read);
            }
            if (line.ToString() != VersionLine) throw new NifBehaviorGraphException($"unsupported NIF version line '{line}'");
            if (reader.ReadUInt32() != FileVersion) throw new NifBehaviorGraphException("unsupported NIF version");
            reader.ReadByte();
            reader.ReadUInt32();
        }

        private static void RequireStreamVersion(BinaryReader reader)
        {
            uint streamVersion = reader.ReadUInt32();
            if (streamVersion != Fallout4StreamVersion) throw new NifBehaviorGraphException($"unsupported stream version {streamVersion}");
        }

        private static void RequireRoom(Stream stream, uint count, int entrySize, string what)
        {
            if (count > (stream.Length - stream.Position) / entrySize)
                throw new NifBehaviorGraphException($"{what} {count} exceeds what the file holds");
        }

        private static void Skip(Stream stream, long length, string what)
        {
            if (length > stream.Length - stream.Position) throw new NifBehaviorGraphException($"a {what} of {length} bytes exceeds what the file holds");
            stream.Position += length;
        }
    }
}
