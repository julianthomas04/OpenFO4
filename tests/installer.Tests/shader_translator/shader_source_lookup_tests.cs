using System.Text.Json;
using AssetConverter.ShaderTranslation;
using AssetConverter.ShaderTranslation.Archive;
using AssetConverter.ShaderTranslation.Dxbc;
using AssetConverter.ShaderTranslation.Installation;
using InstallerTests.Support;
using Xunit;
using static InstallerTests.Support.Sm5Assembler;

namespace InstallerTests.ShaderTranslation
{
    public class ShaderSourceLookupTests
    {
        private static readonly uint[] AllComponents = Swz(X, Y, Z, W);

        private const string FrameBindings = ""","bindings":[{"register":"cb0","name":"frame.cb0","group":0,"binding":0,"external":true}]""";

        private static byte[] Vertex() => FxpBuilder.TinyDxbc(ShaderStage.Vertex);

        private static byte[] Pixel() => FxpBuilder.TinyDxbc(ShaderStage.Pixel);

        private static byte[] PixelCopyingCb0() =>
            new Sm5Assembler(ShaderStage.Pixel).ConstantBufferDeclaration(0, 1).OutputDeclaration(0, 0xF).Temps(1)
                .Instruction(Opcode.Mov, 0, Dst(OperandType.Output, 0, 0xF), ConstantBuffer(0, 0, AllComponents))
                .Instruction(Opcode.Ret, 0).BuildDxbc();

        private static FxpFile Archive(params byte[][] blobs) =>
            new([], blobs.Select((b, i) => new FxpEntry(i, 0, 0, ReadOnlyMemory<byte>.Empty, b)).ToList());

        private static ShaderManifest Manifest(params string[] entries) =>
            ShaderManifestReader.Parse("{\"shaders\":[" + string.Join(",", entries) + "]}");

        private static Dictionary<string, JsonElement> TranslateToRecords(FxpFile fxp, ShaderManifest manifest, TempAssetRoot root)
        {
            ShaderTranslateStep.Translate(fxp, manifest, root.Path);
            using var doc = JsonDocument.Parse(File.ReadAllText(Path.Combine(root.Shaders, "manifest.json")));
            return doc.RootElement.GetProperty("shaders").EnumerateArray().Select(s => s.Clone()).ToDictionary(s => s.GetProperty("name").GetString()!);
        }

        [Fact]
        public void Translate_FindsTheEntryByTheHashOfItsDxbcWhereverItSitsInTheArchive()
        {
            using var root = new TempAssetRoot();
            var fxp = Archive(Vertex(), Pixel(), PixelCopyingCb0());

            var records = TranslateToRecords(fxp, Manifest(FxpBuilder.ManifestEntry("copy_ps", PixelCopyingCb0(), "fragment", FrameBindings)), root);

            var copy = records["copy_ps"];
            Assert.Equal(2, copy.GetProperty("source_blob").GetInt32());
            Assert.Equal(FxpBuilder.Sha256(PixelCopyingCb0()), copy.GetProperty("source_sha256").GetString());
            Assert.Contains("frame.cb0[0]", File.ReadAllText(Path.Combine(root.Shaders, "copy_ps.wgsl")));
        }

        [Fact]
        public void Translate_HashMissingFromArchive_NamesTheShaderAndTheUnexpectedArchive()
        {
            using var root = new TempAssetRoot();
            var manifest = Manifest(FxpBuilder.ManifestEntry("tiny_vs", Vertex(), "vertex"), FxpBuilder.ManifestEntry("lost_ps", PixelCopyingCb0(), "fragment", FrameBindings));

            var ex = Assert.Throws<ShaderTranslateStepException>(() => ShaderTranslateStep.Translate(Archive(Vertex(), Pixel()), manifest, root.Path));

            Assert.Contains("lost_ps", ex.Message);
            Assert.Contains(FxpBuilder.Sha256(PixelCopyingCb0()), ex.Message);
            Assert.Contains("Fallout4 - Shaders.ba2", ex.Message);
            Assert.Contains("not the expected one", ex.Message);
            Assert.False(Directory.Exists(root.Shaders));
        }

        [Fact]
        public void Translate_HashStillPresentAtAnotherPosition_IsNotTreatedAsMissing()
        {
            using var root = new TempAssetRoot();
            var manifest = Manifest(FxpBuilder.ManifestEntry("tiny_vs", Vertex(), "vertex"));

            var shifted = TranslateToRecords(Archive(Pixel(), Pixel(), Vertex()), manifest, root);

            Assert.Equal(2, shifted["tiny_vs"].GetProperty("source_blob").GetInt32());
        }

        [Fact]
        public void Translate_SeveralEntriesWithTheSameHash_PicksTheFirstInArchiveOrder()
        {
            using var root = new TempAssetRoot();
            var fxp = Archive(Pixel(), Vertex(), Vertex(), Vertex());

            var records = TranslateToRecords(fxp, Manifest(FxpBuilder.ManifestEntry("tiny_vs", Vertex(), "vertex")), root);

            Assert.Equal(1, records["tiny_vs"].GetProperty("source_blob").GetInt32());
        }

        [Fact]
        public void Translate_DuplicateEntriesListedOutOfOrder_StillPicksTheLowestBlobId()
        {
            using var root = new TempAssetRoot();
            var entries = new[]
            {
                new FxpEntry(7, 0, 0, ReadOnlyMemory<byte>.Empty, Vertex()),
                new FxpEntry(3, 0, 0, ReadOnlyMemory<byte>.Empty, Vertex()),
            };

            var records = TranslateToRecords(new FxpFile([], entries), Manifest(FxpBuilder.ManifestEntry("tiny_vs", Vertex(), "vertex")), root);

            Assert.Equal(3, records["tiny_vs"].GetProperty("source_blob").GetInt32());
        }

        [Fact]
        public void Translate_TwoNamesForTheSameHash_YieldTheSameRecordAndShaderUnderTheirOwnNames()
        {
            using var root = new TempAssetRoot();
            var fxp = Archive(Pixel(), PixelCopyingCb0(), PixelCopyingCb0());
            var manifest = Manifest(
                FxpBuilder.ManifestEntry("twin_a_ps", PixelCopyingCb0(), "fragment", FrameBindings),
                FxpBuilder.ManifestEntry("twin_b_ps", PixelCopyingCb0(), "fragment", FrameBindings));

            var records = TranslateToRecords(fxp, manifest, root);

            var (a, b) = (records["twin_a_ps"], records["twin_b_ps"]);
            Assert.Equal("twin_a_ps.wgsl", a.GetProperty("file").GetString());
            Assert.Equal("twin_b_ps.wgsl", b.GetProperty("file").GetString());
            foreach (string field in new[] { "stage", "source_blob", "source_sha256", "inputs", "outputs" })
                Assert.Equal(a.GetProperty(field).GetRawText(), b.GetProperty(field).GetRawText());
            Assert.Equal(1, a.GetProperty("source_blob").GetInt32());
            Assert.Equal(
                File.ReadAllText(Path.Combine(root.Shaders, "twin_a_ps.wgsl")).Replace("twin_a_ps", "twin"),
                File.ReadAllText(Path.Combine(root.Shaders, "twin_b_ps.wgsl")).Replace("twin_b_ps", "twin"));
        }
    }
}
