using System.Text;
using NiflySharp;
using NiflySharp.Blocks;
using Xunit;

namespace InstallerTests
{
    /// <summary>A minimal FO4 NIF written by NiflySharp whose root node carries one BSBehaviorGraphExtraData block per given graph file; none when there are none.</summary>
    internal static class BehaviorGraphNif
    {
        public static byte[] Build(params string[] graphFiles)
        {
            var nif = new NifFile(NiVersion.GetFO4(), true);
            var root = nif.GetRootNode();
            root.ExtraDataList = new NiBlockRefArray<NiExtraData>();
            foreach (string graphFile in graphFiles)
            {
                int block = nif.AddBlock(new BSBehaviorGraphExtraData
                {
                    Name = new NiStringRef("BGED"),
                    BehaviourGraphFile = new NiStringRef(graphFile),
                    ControlsBaseSkeleton = false,
                });
                root.ExtraDataList.AddBlockRef(block);
            }
            root.NumExtraDataList = (uint)graphFiles.Length;

            using var stream = new MemoryStream();
            Assert.Equal(0, nif.Save(stream, new NifFileSaveOptions()));
            return stream.ToArray();
        }

        /// <summary>
        /// The same kind of file assembled by hand with one graph block that names header string "Pod.hkx" by <paramref name="graphStringIndex"/>,
        /// so a test can state counts the header claims that the file does not hold.
        /// </summary>
        public static byte[] BuildAssembled(int graphStringIndex = 1, uint blockCount = 1, uint stringCount = 2, uint blockTypeNameLength = 24, uint blockSize = 9)
        {
            const string BlockType = "BSBehaviorGraphExtraData";
            using var stream = new MemoryStream();
            using var writer = new BinaryWriter(stream);
            writer.Write(Encoding.ASCII.GetBytes("Gamebryo File Format, Version 20.2.0.7\n"));
            writer.Write(0x14020007u);
            writer.Write((byte)1);
            writer.Write(12u);
            writer.Write(blockCount);
            writer.Write(130u);
            writer.Write(new byte[4]);
            writer.Write((ushort)1);
            writer.Write(blockTypeNameLength);
            writer.Write(Encoding.ASCII.GetBytes(BlockType));
            writer.Write((ushort)0);
            writer.Write(blockSize);
            writer.Write(stringCount);
            writer.Write(8u);
            foreach (string value in new[] { "BGED", "Pod.hkx" })
            {
                writer.Write((uint)value.Length);
                writer.Write(Encoding.ASCII.GetBytes(value));
            }
            writer.Write(0u);
            writer.Write(0);
            writer.Write(graphStringIndex);
            writer.Write((byte)0);
            writer.Write(1u);
            writer.Write(0u);
            return stream.ToArray();
        }
    }
}
