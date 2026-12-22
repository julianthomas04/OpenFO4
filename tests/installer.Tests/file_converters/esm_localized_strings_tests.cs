using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Strings;
using Xunit;

namespace InstallerTests
{
    // Fallout4.esm stores names as ids into Fallout4_en.*STRINGS; the loader must resolve them from the extracted tables
    // and refuse to read a localized plugin without them.
    public sealed class EsmLocalizedStringsTests : IDisposable
    {
        const string ItemName = "Localized Stimpak";
        const string TerminalHeader = "Localized Header";
        const string TerminalWelcome = "Localized Welcome";
        const string TerminalBody = "Localized Body";
        const string TerminalItem = "Localized Item";
        const string TerminalResponse = "Localized Response";
        const string TerminalDisplay = "Localized Display";
        // A strings table with no entry is its two header fields (entry count, data size), both zero.
        const int EmptyStringTableLength = 8;

        readonly TempDirectory _directory = new();
        readonly string _stringsFolder;
        readonly string _esmPath;

        public EsmLocalizedStringsTests()
        {
            _stringsFolder = Path.Combine(_directory.Path, "extracted", StringTables.FolderName);
            _esmPath = Path.Combine(_directory.Path, "Fallout4.esm");
            WriteLocalizedPlugin();
        }

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(DatabasePath);
            _directory.Dispose();
        }

        void WriteLocalizedPlugin()
        {
            var mod = new Fallout4Mod(ModKey.FromNameAndExtension("Fallout4.esm"), Fallout4Release.Fallout4);
            mod.ModHeader.Flags |= Fallout4ModHeader.HeaderFlag.Localized;
            var stimpak = mod.Ingestibles.AddNew("LocalizedStimpak");
            stimpak.Name = new TranslatedString(Language.English, ItemName);
            var terminal = mod.Terminals.AddNew("LocalizedTerminal");
            terminal.ObjectBounds = new ObjectBounds();
            terminal.HeaderText = new TranslatedString(Language.English, TerminalHeader);
            terminal.WelcomeText = new TranslatedString(Language.English, TerminalWelcome);
            terminal.BodyTexts = [new TerminalBodyText { Text = new TranslatedString(Language.English, TerminalBody) }];
            terminal.MenuItems =
            [
                new TerminalMenuItem
                {
                    ItemText = new TranslatedString(Language.English, TerminalItem),
                    ResponseText = new TranslatedString(Language.English, TerminalResponse),
                    DisplayText = new TranslatedString(Language.English, TerminalDisplay),
                },
            ];
            mod.WriteToBinary(_esmPath);
            Directory.CreateDirectory(Path.GetDirectoryName(_stringsFolder)!);
            Directory.Move(Path.Combine(_directory.Path, "Strings"), _stringsFolder);
        }

        string DatabasePath => Path.Combine(_directory.Path, "data.db");

        Task Load(string? stringsFolder, string table = "items")
        {
            File.Create(DatabasePath).Dispose();
            return new ESMLoader(DatabasePath) { Memory = MemoryBudget.Unlimited(), Strings = stringsFolder is null ? null : new StringTableSet(stringsFolder, "en") }
                .ReloadTablesAsync(_esmPath, TableReloadPlan.Create([table]), TestContext.Current.CancellationToken);
        }

        [Fact]
        public async Task Load_LocalizedTerminal_ResolvesEveryTextFromTheStringTables()
        {
            await Load(_stringsFolder, "terminals");

            Assert.Equal([TerminalHeader, TerminalWelcome, TerminalBody, TerminalItem, TerminalResponse, TerminalDisplay], StoredTerminalTexts());
        }

        [Fact]
        public async Task Load_LocalizedTerminalWhoseStringIdsDoNotResolve_StoresNullForEveryText()
        {
            string tablesWithoutEntries = Path.Combine(_directory.Path, "without-entries");
            Directory.CreateDirectory(tablesWithoutEntries);
            foreach (string table in Directory.GetFiles(_stringsFolder))
                File.WriteAllBytes(Path.Combine(tablesWithoutEntries, Path.GetFileName(table)), new byte[EmptyStringTableLength]);

            await Load(tablesWithoutEntries, "terminals");

            Assert.Equal<string?>([null, null, null, null, null, null], StoredTerminalTexts());
        }

        string?[] StoredTerminalTexts()
        {
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DatabasePath, Pooling = false }.ToString());
            return
            [
                connection.QuerySingle<string?>("SELECT header_text FROM terminals"),
                connection.QuerySingle<string?>("SELECT welcome_text FROM terminals"),
                connection.QuerySingle<string?>("SELECT text FROM terminal_body_texts"),
                connection.QuerySingle<string?>("SELECT item_text FROM terminal_menu_items"),
                connection.QuerySingle<string?>("SELECT response_text FROM terminal_menu_items"),
                connection.QuerySingle<string?>("SELECT display_text FROM terminal_menu_items"),
            ];
        }

        [Fact]
        public async Task Load_LocalizedPlugin_ResolvesNamesFromTheStringTables()
        {
            await Load(_stringsFolder);

            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DatabasePath, Pooling = false }.ToString());
            Assert.Equal(ItemName, connection.QuerySingle<string>("SELECT name FROM items"));
        }

        [Fact]
        public async Task Load_LocalizedPluginWithoutStringsFolder_Throws()
        {
            await Assert.ThrowsAsync<InvalidOperationException>(() => Load(null));
        }

        [Fact]
        public async Task Load_LocalizedPluginWithMissingTables_Throws()
        {
            string empty = Path.Combine(_directory.Path, "empty");
            Directory.CreateDirectory(empty);

            await Assert.ThrowsAsync<FileNotFoundException>(() => Load(empty));
        }
    }
}
