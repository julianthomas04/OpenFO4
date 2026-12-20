using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Noggog;
using Xunit;

namespace InstallerTests
{
    public sealed class EsmLoadFurnitureTests : IDisposable
    {
        readonly TinyPluginDatabase _database = new();

        public void Dispose() => _database.Dispose();

        [Fact]
        public async Task Markers_StoreOffsetRotationAndKeywordAsTheEngineReadsThem()
        {
            var plugin = new TinyPlugin();
            var keyword = plugin.AddKeyword("SitKeyword");
            plugin.AddFurniture("Bench", furniture =>
            {
                furniture.ObjectBounds = new ObjectBounds();
                furniture.MarkerParameters =
                [
                    new FurnitureMarkerParameters
                    {
                        Offset = new P3Float(1f, -2.5f, 3f),
                        RotationZ = 1.5f,
                        Keyword = { FormKey = keyword.FormKey },
                        EntryTypes = (Furniture.EntryParameterType)5,
                    },
                    new FurnitureMarkerParameters(),
                ];
            });
            await _database.LoadAsync(plugin);

            string markers = _database.Query<string>("SELECT markers FROM furniture WHERE form_key = @key", new { key = plugin["Bench"] }).Single();

            Assert.Equal(
                $$"""[{"Offset":{"X":1,"Y":-2.5,"Z":3},"RotationZ":1.5,"Keyword":"{{plugin["SitKeyword"]}}"},{"Offset":{"X":0,"Y":0,"Z":0},"RotationZ":0}]""",
                markers);
        }
    }
}
