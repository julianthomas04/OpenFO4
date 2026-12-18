using AssetConverter.Pipeline;
using AssetConverter.Scripts;
using InstallerTests.Archives;
using Xunit;

namespace InstallerTests.FileConverters.Scripts
{
    // ScriptExtraction against a synthetic game Data folder: archives written by Ba2Builder, loose files on disk.
    public sealed class ScriptExtractionTests : IDisposable
    {
        private static readonly string[] Plugins = ["Fallout4.esm", "DLCRobot.esm", "ccFirst.esl", "ccSecond.esl"];

        private readonly ArchiveTempDir _dir = new();

        private string Data => Path.Combine(_dir.Path, "Data");

        private string Output => Path.Combine(_dir.Path, "scripts");

        public ScriptExtractionTests() => Directory.CreateDirectory(Data);

        public void Dispose() => _dir.Dispose();

        private void Archive(string name, params Ba2File[] files) => File.WriteAllBytes(Path.Combine(Data, name), Ba2Builder.Gnrl(files));

        private void Loose(string relativePath, byte[] content)
        {
            string path = Path.Combine(Data, relativePath);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllBytes(path, content);
        }

        private ScriptExtractionResult Extract() => ScriptExtraction.Scan(Data, Plugins).Extract(Output, MemoryBudget.Unlimited(), ct: TestContext.Current.CancellationToken);

        private byte[] Written(string relativePath) => File.ReadAllBytes(Path.Combine(Output, relativePath));

        [Fact]
        public void Extract_WritesEveryScriptAtItsLowercasedPathBelowScriptsWithTheBytesUnchanged()
        {
            var plain = TestBytes.Random(300, 1);
            var nested = TestBytes.Repeating(5000, 7);
            Archive("Fallout4 - Misc.ba2",
                new Ba2File(@"Scripts\DefaultActivator.pex", plain, Compress: false),
                new Ba2File(@"Scripts\Fragments\Quests\QF_MQ102_0001.pex", nested, Compress: true),
                new Ba2File(@"Scripts\Source\User\Ignored.psc", TestBytes.Random(10, 2), Compress: false),
                new Ba2File(@"Textures\Effects\LUTs\Ignored.pex", TestBytes.Random(10, 3), Compress: false));

            var result = Extract();

            Assert.Equal(plain, Written("defaultactivator.pex"));
            Assert.Equal(nested, Written(Path.Combine("fragments", "quests", "qf_mq102_0001.pex")));
            Assert.Equal(2, result.Files);
            Assert.Equal(plain.Length + nested.Length, result.Bytes);
            Assert.Equal([@"defaultactivator.pex", @"fragments\quests\qf_mq102_0001.pex"],
                Directory.EnumerateFiles(Output, "*", SearchOption.AllDirectories).Select(file => Path.GetRelativePath(Output, file)).Order(StringComparer.Ordinal));
        }

        [Fact]
        public void Extract_TheArchiveOfALaterPluginWinsAndTheOverrideIsReported()
        {
            var baseGame = TestBytes.Random(64, 10);
            var dlc = TestBytes.Random(64, 11);
            Archive("DLCRobot - Main.ba2", new Ba2File(@"Scripts\Shared.pex", dlc, Compress: true));
            Archive("Fallout4 - Misc.ba2", new Ba2File(@"scripts\SHARED.pex", baseGame, Compress: true), new Ba2File(@"Scripts\Only.pex", baseGame, Compress: false));

            var result = Extract();

            Assert.Equal(dlc, Written("shared.pex"));
            var entry = Assert.Single(result.Overrides);
            Assert.Equal(("shared.pex", "DLCRobot - Main.ba2"), (entry.Destination, entry.Winner));
            Assert.Equal(["Fallout4 - Misc.ba2"], entry.Overridden);
            Assert.Equal(2, result.Files);
        }

        [Fact]
        public void Extract_LooseFilesOverrideEveryArchive()
        {
            var archived = TestBytes.Random(32, 20);
            var loose = TestBytes.Random(48, 21);
            Archive("ccSecond - Main.ba2", new Ba2File(@"Scripts\Sub\Mine.pex", archived, Compress: false));
            Loose(Path.Combine("Scripts", "Sub", "Mine.pex"), loose);
            Loose(Path.Combine("Scripts", "LooseOnly.pex"), loose);

            var result = Extract();

            Assert.Equal(loose, Written(Path.Combine("sub", "mine.pex")));
            Assert.Equal(loose, Written("looseonly.pex"));
            Assert.Equal(@"Data\Scripts (loose files)", Assert.Single(result.Overrides).Winner);
        }

        [Theory]
        [InlineData(@"Scripts\..\..\Escaped.pex")]
        [InlineData(@"Scripts\Sub\..\..\Escaped.pex")]
        [InlineData(@"Scripts\\Escaped.pex")]
        [InlineData(@"Scripts\C:\Escaped.pex")]
        [InlineData(@"Scripts\Escaped.pex:stream.pex")]
        public void Extract_AnEntryWhosePathLeavesTheScriptsFolderIsSkippedAndReported(string entry)
        {
            var good = TestBytes.Random(40, 40);
            Archive("Fallout4 - Misc.ba2", new Ba2File(entry, TestBytes.Random(40, 41), Compress: false), new Ba2File(@"Scripts\Fine.pex", good, Compress: false));

            var result = Extract();

            Assert.Equal(good, Written("fine.pex"));
            Assert.Equal(1, result.Files);
            var rejected = Assert.Single(result.Rejected);
            Assert.Equal(("Fallout4 - Misc.ba2", entry), (rejected.Source, rejected.EntryPath));
            Assert.Equal(["fine.pex"], Directory.EnumerateFiles(_dir.Path, "*.pex", SearchOption.AllDirectories).Select(Path.GetFileName));
        }

        [Fact]
        public void Scan_ArchivesWithoutScriptsAreNoSource()
        {
            Archive("Fallout4 - Textures1.ba2", new Ba2File(@"Textures\a.dds", TestBytes.Random(8, 30), Compress: false));
            Archive("Fallout4 - Misc.ba2", new Ba2File(@"Scripts\A.pex", TestBytes.Random(8, 31), Compress: false));

            var scan = ScriptExtraction.Scan(Data, Plugins);

            Assert.Equal(["Fallout4 - Misc.ba2"], scan.Sources.Select(source => source.Name));
            Assert.Equal(1, scan.FileCount);
        }

        [Fact]
        public void Sort_OrdersArchivesByTheirPluginThenByNameAndPutsUnknownOnesLast()
        {
            string[] archives = ["Unknown - Main.ba2", "ccSecond - Main.ba2", "DLCRobot - Textures.ba2", "ccFirst - Main.ba2", "Fallout4 - Misc.ba2", "DLCRobot - Main.ba2", "Fallout4 - Animations.ba2"];

            var sorted = ScriptArchiveOrder.Sort(archives, Plugins);

            Assert.Equal(["Fallout4 - Animations.ba2", "Fallout4 - Misc.ba2", "DLCRobot - Main.ba2", "DLCRobot - Textures.ba2", "ccFirst - Main.ba2", "ccSecond - Main.ba2", "Unknown - Main.ba2"], sorted);
        }

        [Fact]
        public void PluginOrder_PutsTheDlcMastersBeforeTheCreationClubPluginsInTheirListedOrder()
        {
            File.WriteAllLines(Path.Combine(_dir.Path, ScriptArchiveOrder.CreationClubListFileName), ["ccZeta.esl", "", "  ccAlpha.esm  "]);

            var order = ScriptArchiveOrder.PluginOrder(_dir.Path);

            Assert.Equal("Fallout4.esm", order[0]);
            Assert.True(order.ToList().IndexOf("DLCNukaWorld.esm") > order.ToList().IndexOf("DLCRobot.esm"));
            Assert.Equal(["ccZeta.esl", "ccAlpha.esm"], order.TakeLast(2));
        }

        [Theory]
        [InlineData("DefaultActivator", "defaultactivator.pex")]
        [InlineData("Fragments:Quests:QF_MQ102_0001", @"fragments\quests\qf_mq102_0001.pex")]
        public void OfScriptName_NamesTheFileTheExtractionWritesForTheScript(string scriptName, string expected)
        {
            Assert.Equal(expected, ScriptPaths.OfScriptName(scriptName));
        }
    }
}
