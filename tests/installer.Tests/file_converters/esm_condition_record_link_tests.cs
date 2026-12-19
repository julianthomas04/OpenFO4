using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Noggog;
using Xunit;

namespace InstallerTests
{
    // Which condition parameters are stored as a record link. Mutagen reads the same four bytes into the number and the
    // link of every parameter; the tables keep the link only where the parameter names a record in Fallout 4. The
    // conditions travel through a real binary plugin and the real loader, here on the music track table.
    public sealed class EsmConditionRecordLinkTests : IDisposable
    {
        readonly TempDirectory _directory = new();
        readonly string _dbPath;

        public EsmConditionRecordLinkTests() => _dbPath = Path.Combine(_directory.Path, "data.db");

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(_dbPath);
            _directory.Dispose();
        }

        async Task<dynamic> LoadSingleConditionAsync(TinyPlugin plugin, Condition condition)
        {
            plugin.AddMusicTrack("Track", track =>
            {
                track.Type = MusicTrack.TypeEnum.SilentTrack;
                track.Conditions = [condition];
            });
            string esmPath = plugin.Write(_directory.Path);
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(esmPath, ct: TestContext.Current.CancellationToken);

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = _dbPath, Pooling = false }.ToString());
            connection.Open();
            return connection.QuerySingle("SELECT * FROM music_track_conditions WHERE track = @key", new { key = plugin["Track"] });
        }

        [Theory]
        [InlineData(Condition.Function.GetValue)]
        [InlineData(Condition.Function.GetBaseValue)]
        [InlineData(Condition.Function.GetPermanentValue)]
        [InlineData(Condition.Function.GetValuePercent)]
        public async Task AnActorValueParameterIsStoredAsTheLinkToItsActorValue(Condition.Function function)
        {
            var plugin = new TinyPlugin();
            plugin.AddActorValue("Suspicious");
            var condition = plugin.RecordParameterCondition(function, "Suspicious", CompareOperator.EqualTo, 1f);

            var row = await LoadSingleConditionAsync(plugin, condition);

            Assert.Equal(plugin["Suspicious"], row.param1_record);
            Assert.Null(row.param2_record);
        }

        [Fact]
        public async Task AnEquipTypeParameterIsStoredAsTheLinkToItsEquipType()
        {
            var plugin = new TinyPlugin();
            plugin.AddEquipType("OneHandSword");
            var condition = plugin.RecordParameterCondition(Condition.Function.GetIsUsedItemEquipType, "OneHandSword", CompareOperator.EqualTo, 1f);

            var row = await LoadSingleConditionAsync(plugin, condition);

            Assert.Equal(plugin["OneHandSword"], row.param1_record);
        }

        [Theory]
        [InlineData(Condition.Function.GetPos, 1)]
        [InlineData(Condition.Function.GetIsSex, 1)]
        [InlineData(Condition.Function.GetWithinPackageLocation, 1)]
        [InlineData(Condition.Function.GetInCurrentLocationAlias, 1)]
        [InlineData(Condition.Function.GetIsAliasRef, 1)]
        [InlineData(Condition.Function.GetIsObjectType, 1)]
        [InlineData(Condition.Function.GetNumericPackageData, 1)]
        [InlineData(Condition.Function.GetStageDone, 2)]
        [InlineData(Condition.Function.GetWithinDistance, 2)]
        public async Task ANumberParameterThatEqualsARecordsFormIdIsStoredAsANumberOnly(Condition.Function function, int position)
        {
            var plugin = new TinyPlugin();
            plugin.AddActorValue("Anchor");
            int numberEqualToARecordId = (int)plugin.FormKeyOf("Anchor").ID;
            var data = new FunctionConditionData { Function = function };
            if (position == 1) data.ParameterOneNumber = numberEqualToARecordId;
            else data.ParameterTwoNumber = numberEqualToARecordId;
            var condition = new ConditionFloat { Data = data, CompareOperator = CompareOperator.EqualTo, ComparisonValue = 1f };

            var row = await LoadSingleConditionAsync(plugin, condition);

            Assert.Equal((long)numberEqualToARecordId, position == 1 ? row.param1_num : row.param2_num);
            Assert.Null(position == 1 ? row.param1_record : row.param2_record);
        }
    }
}
