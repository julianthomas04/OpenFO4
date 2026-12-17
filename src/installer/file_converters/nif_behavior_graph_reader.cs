using NiflySharp;
using NiflySharp.Stream;

namespace AssetConverter
{
    /// <summary>
    /// Reads the behavior graph a model names, without loading the model: only the NIF header (block types, block sizes, strings) and the
    /// few bytes of each BSBehaviorGraphExtraData block are read, so a scan over every staged NIF costs one small read per file.
    /// The block holds the name of the extra data, the behavior graph project file and whether the graph controls the base skeleton
    /// (nif.xml, FO4: two string table indices, then a byte).
    /// </summary>
    internal static class NifBehaviorGraphReader
    {
        public const string BlockTypeName = "BSBehaviorGraphExtraData";

        private const int HeaderReadBufferSize = 16 * 1024;
        private const int StringIndexSize = sizeof(int);
        private const int GraphFileOffset = StringIndexSize;
        private const int MinimumBlockSize = GraphFileOffset + StringIndexSize;

        /// <returns>The project path of each BSBehaviorGraphExtraData block of the NIF at <paramref name="path"/>, in block order; empty when the model names no graph.</returns>
        /// <exception cref="NifBehaviorGraphException">The header or a graph block cannot be read.</exception>
        public static IReadOnlyList<string> Read(string path)
        {
            using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read, HeaderReadBufferSize);
            return Read(stream);
        }

        /// <exception cref="NifBehaviorGraphException">The header or a graph block cannot be read.</exception>
        public static IReadOnlyList<string> Read(Stream stream)
        {
            var header = new NiHeader();
            try
            {
                int stringCount = NifHeaderPrescan.Check(stream);
                header.Read(new NiStreamReader(stream, new NifFile()));
                if (!header.Valid) throw new NifBehaviorGraphException("not a readable NIF header");

                var graphBlocks = Enumerable.Range(0, header.BlockCount).Where(block => header.GetBlockTypeNameById(block) == BlockTypeName).ToList();
                if (graphBlocks.Count == 0) return [];

                var blockStarts = BlockStarts(header, stream.Position);
                return graphBlocks.Select(block => ReadGraphFile(stream, header, stringCount, blockStarts[block], block)).ToList();
            }
            catch (EndOfStreamException e)
            {
                throw new NifBehaviorGraphException("the file ends inside the header or the graph block", e);
            }
        }

        private static long[] BlockStarts(NiHeader header, long blocksStart)
        {
            var starts = new long[header.BlockCount];
            for (int block = 1; block < starts.Length; block++)
                starts[block] = starts[block - 1] + header.GetBlockSize(block - 1);
            for (int block = 0; block < starts.Length; block++)
                starts[block] += blocksStart;
            return starts;
        }

        private static string ReadGraphFile(Stream stream, NiHeader header, int stringCount, long blockStart, int block)
        {
            if (header.GetBlockSize(block) < MinimumBlockSize)
                throw new NifBehaviorGraphException($"block {block} ({BlockTypeName}) is {header.GetBlockSize(block)} bytes, too short for its string indices");

            stream.Seek(blockStart + GraphFileOffset, SeekOrigin.Begin);
            var index = new byte[StringIndexSize];
            stream.ReadExactly(index);
            int stringIndex = BitConverter.ToInt32(index);
            if (stringIndex >= stringCount)
                throw new NifBehaviorGraphException($"block {block} ({BlockTypeName}) names header string {stringIndex} of {stringCount}");
            return stringIndex < 0 ? "" : header.GetString(stringIndex) ?? "";
        }
    }

    internal sealed class NifBehaviorGraphException(string message, Exception? inner = null) : Exception(message, inner);
}
