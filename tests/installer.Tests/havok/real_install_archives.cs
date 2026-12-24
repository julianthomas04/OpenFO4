using SharpBSABA2;
using SharpBSABA2.BA2Util;
using Xunit;

namespace InstallerTests.Havok
{
    /// <summary>Reads Havok files straight from the archives of the Fallout 4 install named by <c>OPENFO4_FO4_PATH</c>; skips the test when none is named.</summary>
    internal static class RealInstallArchives
    {
        /// <summary>The hkx files of <paramref name="archive"/> whose archive path passes <paramref name="acceptPath"/>, read one at a time.</summary>
        public static IEnumerable<(string Path, byte[] Data)> ReadHkxFiles(string archive, Func<string, bool> acceptPath)
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");
            var ba2 = new BA2(Path.Combine(game!, "Data", archive));
            try
            {
                foreach (ArchiveEntry entry in ba2.Files.Where(e => e.FullPath.EndsWith(".hkx", StringComparison.OrdinalIgnoreCase) && acceptPath(e.FullPath)))
                {
                    using var data = entry.GetDataStream();
                    yield return (entry.FullPath, data.ToArray());
                }
            }
            finally
            {
                ba2.Close();
            }
        }
    }
}
