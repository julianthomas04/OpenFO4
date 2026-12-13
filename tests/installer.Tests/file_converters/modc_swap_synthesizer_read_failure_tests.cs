using AssetConverter;
using Dapper;
using InstallerTests.Support;
using Xunit;

namespace InstallerTests
{
    // Regression: MODC read failures were recorded after the ESM loader had printed its summary, so nobody reported them.
    // Run owns a tally and prints it itself. The census it builds is process-wide, so the class shares the static-state collection.
    [Collection(StaticStateCollections.NifConverterState)]
    public sealed class ModcSwapSynthesizerReadFailureTests : IClassFixture<ModcSwapSynthesizerTests.StagedMaterials>, IDisposable
    {
        readonly ModcSwapSynthesizerTests.StagedMaterials _staged;
        readonly TempDirectory _output = new();
        readonly SchemaDatabase _db = SchemaDatabase.CreateAsync().GetAwaiter().GetResult();

        public ModcSwapSynthesizerReadFailureTests(ModcSwapSynthesizerTests.StagedMaterials staged) => _staged = staged;

        public void Dispose()
        {
            _db.Dispose();
            _output.Dispose();
            MaterialCensus.Reset();
        }

        [Fact]
        public async Task Run_TableWithoutModelPath_PrintsItsOwnReadFailureSummary()
        {
            _db.Execute("INSERT INTO statics (form_key, model_path) VALUES ('000001:Fixture.esm', 'modc_test\\model.nif')");
            _db.Execute("INSERT INTO base_material_swaps (form_key, material_swap, color_remap_index) VALUES ('000001:Fixture.esm', NULL, 0.5)");
            _db.Execute("DROP TABLE trees");
            await _db.Connection.ExecuteAsync("PRAGMA wal_checkpoint(TRUNCATE)");
            using var printed = new StringWriter();

            using (FlowConsole.RedirectOut(printed))
                ModcSwapSynthesizer.Run(_db.DatabasePath, Path.Combine(_output.Path, "meshes"), _staged.Root, null, TestContext.Current.CancellationToken);

            Assert.Contains("WARNING: 1 unreadable reads at MODC model_path lookup (table without model_path) (first: trees - ", printed.ToString());
        }
    }
}
