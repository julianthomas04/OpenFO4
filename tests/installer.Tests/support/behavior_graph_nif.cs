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
    }
}
