using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Xunit;

namespace InstallerTests
{
    // The placed_primitives table. A real binary plugin built from Mutagen's in-memory records is loaded through the real loader;
    // the engine reads the rows through src/engine/src/assets/db/placed_primitives.rs.
    public sealed class EsmLoadPlacedPrimitiveTests : IDisposable
    {
        const int XprmBoundsOffset = 6;
        const int XprmFloatBytes = sizeof(float);

        readonly TempDirectory _directory = new();
        readonly string _dbPath;

        public EsmLoadPlacedPrimitiveTests() => _dbPath = Path.Combine(_directory.Path, "data.db");

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(_dbPath);
            _directory.Dispose();
        }

        SqliteConnection Open()
        {
            var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = _dbPath, Pooling = false }.ToString());
            connection.Open();
            return connection;
        }

        async Task<SqliteConnection> LoadAsync(string esmPath)
        {
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(esmPath, ct: TestContext.Current.CancellationToken);
            return Open();
        }

        static PlacedPrimitive Box(float x, float y, float z) => new()
        {
            Bounds = new Noggog.P3Float(x, y, z),
            Color = System.Drawing.Color.FromArgb(255, 10, 20, 30),
            Unknown = 0.25f,
            Type = PlacedPrimitive.TypeEnum.Box,
        };

        static TinyPlugin PluginWithPrimitives()
        {
            var plugin = new TinyPlugin();
            plugin.AddWorldspace("VolumeWorld");
            plugin.AddStatic("VolumeBase", "volume.nif");
            plugin.PlaceInExterior("BoxRef", "VolumeBase", placed => placed.Primitive = Box(120f, 80.5f, 40f));
            plugin.PlaceInPersistentCell("PersistentRef", "VolumeBase", placed => placed.Primitive = Box(2f, 4f, 6f));
            plugin.PlaceInInterior("InteriorRef", "VolumeBase", placed => placed.Primitive = Box(8f, 10f, 12f));
            plugin.PlaceInExterior("PlainRef", "VolumeBase");
            plugin.PlaceInExterior("DeletedRef", "VolumeBase", placed =>
            {
                placed.Primitive = Box(1f, 1f, 1f);
                placed.IsDeleted = true;
            });
            plugin.PlaceBaselessInExterior("BaselessRef").Primitive = Box(1f, 1f, 1f);
            return plugin;
        }

        [Fact]
        public async Task PlacedPrimitives_StoreTheXprmOfEveryKeptRefAndNothingForTheOthers()
        {
            var plugin = PluginWithPrimitives();

            using var connection = await LoadAsync(plugin.Write(_directory.Path));
            var rows = connection.Query<(string Ref, long Type, double X, double Y, double Z, long R, long G, long B, double Unknown)>(
                "SELECT ref, type, bounds_x, bounds_y, bounds_z, color_r, color_g, color_b, unknown FROM placed_primitives ORDER BY ref").ToList();

            var box = (long)PlacedPrimitive.TypeEnum.Box;
            Assert.Equal(
                new[]
                {
                    (plugin["BoxRef"], box, 120.0, 80.5, 40.0, 10L, 20L, 30L, 0.25),
                    (plugin["PersistentRef"], box, 2.0, 4.0, 6.0, 10L, 20L, 30L, 0.25),
                    (plugin["InteriorRef"], box, 8.0, 10.0, 12.0, 10L, 20L, 30L, 0.25),
                }.OrderBy(row => row.Item1, StringComparer.Ordinal),
                rows);
        }

        // The plugin reader library doubles the XPRM bounds on reading (and halves them on writing), so the table holds a box's full edge
        // length. The engine halves the stored value again; a library that stopped doubling would silently shrink every trigger volume.
        [Fact]
        public async Task PlacedPrimitives_StoreTwiceTheRawXprmBounds()
        {
            var plugin = new TinyPlugin();
            plugin.AddWorldspace("VolumeWorld");
            plugin.AddStatic("VolumeBase", "volume.nif");
            plugin.PlaceInExterior("BoxRef", "VolumeBase", placed => placed.Primitive = Box(120f, 80f, 40f));
            string esmPath = plugin.Write(_directory.Path);

            float[] raw = RawXprmBounds(esmPath);
            using var connection = await LoadAsync(esmPath);
            var stored = connection.QuerySingle<(double X, double Y, double Z)>("SELECT bounds_x AS X, bounds_y AS Y, bounds_z AS Z FROM placed_primitives");

            Assert.Equal([60f, 40f, 20f], raw);
            Assert.Equal((raw[0] * 2.0, raw[1] * 2.0, raw[2] * 2.0), stored);
        }

        const uint NavigationCutLayer = 49;
        const uint SolidLayer = 1;

        static TinyPlugin PluginWithLayers()
        {
            var plugin = new TinyPlugin();
            plugin.AddWorldspace("VolumeWorld");
            plugin.AddStatic("VolumeBase", "volume.nif");
            plugin.PlaceInExterior("CutRef", "VolumeBase", placed =>
            {
                placed.Primitive = Box(2f, 4f, 6f);
                placed.CollisionLayer = NavigationCutLayer;
            });
            plugin.PlaceInInterior("SolidRef", "VolumeBase", placed =>
            {
                placed.Primitive = Box(8f, 10f, 12f);
                placed.CollisionLayer = SolidLayer;
            });
            plugin.PlaceInExterior("LayerlessRef", "VolumeBase", placed => placed.Primitive = Box(1f, 2f, 3f));
            return plugin;
        }

        [Fact]
        public async Task PlacedPrimitives_StoreTheXtriCollisionLayerIndexAndNullWithoutOne()
        {
            var plugin = PluginWithLayers();

            using var connection = await LoadAsync(plugin.Write(_directory.Path));
            var layers = connection.Query<(string Ref, long? Layer)>("SELECT ref, collision_layer FROM placed_primitives ORDER BY ref").ToList();

            Assert.Equal(
                new (string, long?)[]
                {
                    (plugin["CutRef"], NavigationCutLayer),
                    (plugin["SolidRef"], SolidLayer),
                    (plugin["LayerlessRef"], null),
                }.OrderBy(row => row.Item1, StringComparer.Ordinal),
                layers);
        }

        [Fact]
        public async Task ReloadingThePlacedPrimitives_AddsTheLayerColumnToADatabaseThatPredatesIt()
        {
            var plugin = PluginWithLayers();
            string esmPath = plugin.Write(_directory.Path);
            using (var connection = await LoadAsync(esmPath))
                connection.Execute("ALTER TABLE placed_primitives DROP COLUMN collision_layer");

            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(esmPath, TableReloadPlan.Create(["placed_primitives"]), TestContext.Current.CancellationToken);

            using var reloaded = Open();
            Assert.Equal((long)NavigationCutLayer, reloaded.QuerySingle<long>("SELECT collision_layer FROM placed_primitives WHERE ref = @cut", new { cut = plugin["CutRef"] }));
        }

        [Fact]
        public void PlacedPrimitivesTable_IsItsOwnJobThatReloadsNeitherCellsNorRecords()
        {
            var plan = TableReloadPlan.Create(["placed_primitives"]);

            Assert.Equal(["placed_primitives"], plan.Tables);
            Assert.Empty(plan.RecordTypes);
            Assert.False(plan.NeedsRawScans);
        }

        [Fact]
        public async Task ReloadingThePlacedPrimitives_RefillsThemWithoutRunningTheCellsJob()
        {
            string esmPath = PluginWithPrimitives().Write(_directory.Path);
            using (await LoadAsync(esmPath)) { }
            using (var connection = Open())
            {
                connection.Execute("DELETE FROM placed_primitives");
                connection.Execute("UPDATE placed_objects SET base_object = 'untouched by the reload'");
            }

            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(esmPath, TableReloadPlan.Create(["placed_primitives"]), TestContext.Current.CancellationToken);

            using var reloaded = Open();
            Assert.Equal(3, reloaded.ExecuteScalar<long>("SELECT COUNT(*) FROM placed_primitives"));
            Assert.Equal(0, reloaded.ExecuteScalar<long>("SELECT COUNT(*) FROM placed_objects WHERE base_object <> 'untouched by the reload'"));
        }

        // The installer reads one plugin, but a reload may read another that overrides the same references: the later read wins.
        [Fact]
        public async Task ReloadingFromALaterPlugin_ReplacesThePrimitiveOfTheSameRef()
        {
            string earlier = PluginWithOneBox(Box(120f, 80f, 40f)).Write(_directory.Path);
            using (await LoadAsync(earlier)) { }
            string later = PluginWithOneBox(Box(10f, 20f, 30f)).Write(_directory.Path);

            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(later, TableReloadPlan.Create(["placed_primitives"]), TestContext.Current.CancellationToken);

            using var reloaded = Open();
            var rows = reloaded.Query<(double X, double Y, double Z)>("SELECT bounds_x, bounds_y, bounds_z FROM placed_primitives").ToList();
            Assert.Equal([(10.0, 20.0, 30.0)], rows);
        }

        static TinyPlugin PluginWithOneBox(PlacedPrimitive primitive)
        {
            var plugin = new TinyPlugin();
            plugin.AddWorldspace("VolumeWorld");
            plugin.AddStatic("VolumeBase", "volume.nif");
            plugin.PlaceInExterior("BoxRef", "VolumeBase", placed => placed.Primitive = primitive);
            return plugin;
        }
        // The bytes of the plugin's only XPRM subrecord: signature, 2-byte size, then the three bound floats.
        static float[] RawXprmBounds(string esmPath)
        {
            byte[] bytes = File.ReadAllBytes(esmPath);
            int signature = bytes.AsSpan().IndexOf("XPRM"u8);
            Assert.True(signature >= 0, "The plugin has no XPRM subrecord.");
            return Enumerable.Range(0, 3)
                .Select(axis => BitConverter.ToSingle(bytes, signature + XprmBoundsOffset + axis * XprmFloatBytes))
                .ToArray();
        }
    }
}
