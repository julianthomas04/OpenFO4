using System.Text.Json;
using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Xunit;

namespace InstallerTests
{
    // The NPC template and keyword data. A real binary plugin built from Mutagen's in-memory records is loaded through the real loader;
    // the engine reads these rows through src/engine/src/assets/db/quest_world.rs.
    public sealed class EsmLoadNpcTemplateTests : IDisposable
    {
        readonly TempDirectory _directory = new();
        readonly string _dbPath;

        public EsmLoadNpcTemplateTests() => _dbPath = Path.Combine(_directory.Path, "data.db");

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

        async Task<SqliteConnection> LoadAsync(TinyPlugin plugin)
        {
            string esmPath = plugin.Write(_directory.Path);
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(esmPath, ct: TestContext.Current.CancellationToken);
            return Open();
        }

        static List<string> Strings(string json) => JsonSerializer.Deserialize<List<string>>(json)!;

        [Fact]
        public async Task Npc_StoresTheTemplateLinkAndTheTemplateFlags()
        {
            var plugin = new TinyPlugin();
            var template = plugin.AddNpc("TemplateNpc");
            plugin.AddNpc("Guard", npc =>
            {
                npc.DefaultTemplate.FormKey = template.FormKey;
                npc.UseTemplateActors = Npc.TemplateActorType.AiPackages | Npc.TemplateActorType.DefPackList | Npc.TemplateActorType.Keywords;
            });

            using var connection = await LoadAsync(plugin);
            var row = connection.QuerySingle<(string? Template, long? TemplateFlags)>(
                "SELECT template, template_flags FROM npcs WHERE form_key = @key", new { key = plugin["Guard"] });

            Assert.Equal((plugin["TemplateNpc"], (long)(Npc.TemplateActorType.AiPackages | Npc.TemplateActorType.DefPackList | Npc.TemplateActorType.Keywords)), row);
        }

        [Fact]
        public async Task Npc_WithoutATemplate_StoresANullTemplateAndZeroFlags()
        {
            var plugin = new TinyPlugin();
            plugin.AddNpc("Loner");

            using var connection = await LoadAsync(plugin);
            var row = connection.QuerySingle<(string? Template, long? TemplateFlags)>(
                "SELECT template, template_flags FROM npcs WHERE form_key = @key", new { key = plugin["Loner"] });

            Assert.Equal((null, 0L), row);
        }

        [Fact]
        public async Task TemplateActors_StoreTheSlotOfEachNonNullEntryAndNothingForTheRest()
        {
            var plugin = new TinyPlugin();
            var aiTemplate = plugin.AddNpc("AiTemplate");
            var defaultsTemplate = plugin.AddNpc("DefaultsTemplate");
            plugin.AddNpc("Guard", npc =>
            {
                npc.TemplateActors = new TemplateActors();
                npc.TemplateActors.AiPackagesTemplate.FormKey = aiTemplate.FormKey;
                npc.TemplateActors.DefPackListTemplate.FormKey = defaultsTemplate.FormKey;
            });
            plugin.AddNpc("Loner");

            using var connection = await LoadAsync(plugin);

            Assert.Equal(
                [(5L, plugin["AiTemplate"]), (10L, plugin["DefaultsTemplate"])],
                connection.Query<(long Slot, string Template)>("SELECT slot, template FROM npc_template_actors WHERE npc = @key ORDER BY slot", new { key = plugin["Guard"] }).ToList());
            Assert.Equal(0L, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM npc_template_actors WHERE npc = @key", new { key = plugin["Loner"] }));
        }

        [Fact]
        public void NpcTemplateActorsTable_ReloadsWithTheNpcJobAndNothingElse()
        {
            var plan = TableReloadPlan.Create(["npc_template_actors"]);

            Assert.Equal(["npc_factions", "npc_template_actors", "npcs"], plan.Tables);
            Assert.Equal(["NPC_"], plan.RecordTypes);
            Assert.False(plan.NeedsRawScans);
        }

        [Fact]
        public async Task Npc_Keywords_AreFormKeyStringsInRecordOrder()
        {
            var plugin = new TinyPlugin();
            var first = plugin.AddKeyword("FirstKeyword");
            var second = plugin.AddKeyword("SecondKeyword");
            plugin.AddNpc("Tagged", npc => npc.Keywords = [new Mutagen.Bethesda.Plugins.FormLink<IKeywordGetter>(second.FormKey), new Mutagen.Bethesda.Plugins.FormLink<IKeywordGetter>(first.FormKey)]);
            plugin.AddNpc("Untagged");

            using var connection = await LoadAsync(plugin);
            string? Keywords(string editorId) => connection.ExecuteScalar<string?>("SELECT keywords FROM npcs WHERE form_key = @key", new { key = plugin[editorId] });

            Assert.Equal([plugin["SecondKeyword"], plugin["FirstKeyword"]], Strings(Keywords("Tagged")!));
            Assert.Null(Keywords("Untagged"));
        }

        [Fact]
        public async Task ReloadingTheNpcTables_FillsTheTemplateRowsOfADatabaseFromAnOlderInstaller()
        {
            var plugin = new TinyPlugin();
            var template = plugin.AddNpc("TemplateNpc");
            plugin.AddNpc("Guard", npc => npc.TemplateActors = new TemplateActors { StatsTemplate = { FormKey = template.FormKey } });
            string esmPath = plugin.Write(_directory.Path);
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(esmPath, ct: TestContext.Current.CancellationToken);
            using (var connection = Open())
            {
                connection.Execute("DELETE FROM npc_template_actors");
                connection.Execute("UPDATE npcs SET template_flags = NULL, keywords = NULL");
            }

            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.ReloadTablesAsync(esmPath, TableReloadPlan.Create(["npc_template_actors"]), TestContext.Current.CancellationToken);

            using var reloaded = Open();
            Assert.Equal(1L, reloaded.ExecuteScalar<long>("SELECT COUNT(*) FROM npc_template_actors"));
            Assert.Equal(0L, reloaded.ExecuteScalar<long>("SELECT COUNT(*) FROM npcs WHERE template_flags IS NULL"));
        }
    }
}
