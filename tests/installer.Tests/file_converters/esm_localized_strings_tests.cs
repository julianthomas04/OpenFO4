using System.Text.RegularExpressions;
using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using InstallerTests.Support;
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
        const string TerminalName = "Localized Terminal Name";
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
            AddLocalizedTerminal(mod, "LocalizedTerminal");
            mod.WriteToBinary(_esmPath);
            Directory.CreateDirectory(Path.GetDirectoryName(_stringsFolder)!);
            Directory.Move(Path.Combine(_directory.Path, "Strings"), _stringsFolder);
        }

        static void AddLocalizedTerminal(Fallout4Mod mod, string editorId)
        {
            var terminal = mod.Terminals.AddNew(editorId);
            terminal.ObjectBounds = new ObjectBounds();
            terminal.Name = new TranslatedString(Language.English, TerminalName);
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
        }

        // The writer cannot produce a text without an id, so the id bytes of a written terminal are cleared: 0 is how a plugin says "no text".
        static void ClearStringIds(string esmPath, params string[] subrecords)
        {
            byte[] bytes = File.ReadAllBytes(esmPath);
            foreach (string subrecord in subrecords)
            {
                byte[] header = [.. System.Text.Encoding.ASCII.GetBytes(subrecord), 4, 0];
                int at = bytes.AsSpan().IndexOf(header);
                Assert.True(at >= 0, $"the written plugin has no four byte {subrecord} subrecord");
                bytes.AsSpan(at + header.Length, sizeof(uint)).Clear();
            }
            File.WriteAllBytes(esmPath, bytes);
        }

        string DatabasePath => Path.Combine(_directory.Path, "data.db");

        async Task<string> Load(string? stringsFolder, string table = "items", string? esmPath = null)
        {
            File.Create(DatabasePath).Dispose();
            var output = new StringWriter();
            using (FlowConsole.RedirectOut(output))
            {
                await new ESMLoader(DatabasePath) { Memory = MemoryBudget.Unlimited(), Strings = stringsFolder is null ? null : new StringTableSet(stringsFolder, "en") }
                    .ReloadTablesAsync(esmPath ?? _esmPath, TableReloadPlan.Create([table]), TestContext.Current.CancellationToken);
            }
            return output.ToString();
        }

        static string[] Warnings(string output) => output.Split(Environment.NewLine, StringSplitOptions.RemoveEmptyEntries).Where(line => line.Contains("WARNING")).ToArray();

        [Fact]
        public async Task Load_LocalizedTerminal_ResolvesEveryTextFromTheStringTables()
        {
            string output = await Load(_stringsFolder, "terminals");

            Assert.Equal([TerminalName, TerminalHeader, TerminalWelcome, TerminalBody, TerminalItem, TerminalResponse, TerminalDisplay], StoredTerminalTexts());
            Assert.Empty(Warnings(output));
        }

        [Fact]
        public async Task Load_LocalizedTerminalWhoseStringIdsDoNotResolve_StoresNullForEveryText()
        {
            string tablesWithoutEntries = Path.Combine(_directory.Path, "without-entries");
            Directory.CreateDirectory(tablesWithoutEntries);
            foreach (string table in Directory.GetFiles(_stringsFolder))
                File.WriteAllBytes(Path.Combine(tablesWithoutEntries, Path.GetFileName(table)), new byte[EmptyStringTableLength]);

            string output = await Load(tablesWithoutEntries, "terminals");

            Assert.Equal<string?>([null, null, null, null, null, null, null], StoredTerminalTexts());
            string terminal = ConnectionQuery<string>("SELECT form_key FROM terminals");
            var warnings = Warnings(output);
            Assert.Equal(7, warnings.Length);
            foreach (string field in new[] { "terminals.name", "terminals.header_text", "terminals.welcome_text", "terminal_body_texts[0].text", "terminal_menu_items[0].item_text", "terminal_menu_items[0].response_text", "terminal_menu_items[0].display_text" })
                Assert.Matches($@"^  WARNING: {Regex.Escape(terminal)} {Regex.Escape(field)}: string id 0x[0-9A-F]{{8}} has no entry in the string tables, stored as NULL$", Assert.Single(warnings, warning => warning.Contains($" {field}:")));
            Assert.DoesNotContain(warnings, warning => warning.Contains("string id 0x00000000"));
        }

        [Fact]
        public async Task Load_LocalizedTerminalWithoutTexts_StoresNullAndWarnsOfNothing()
        {
            string directory = Path.Combine(_directory.Path, "without-texts");
            Directory.CreateDirectory(directory);
            string esmPath = Path.Combine(directory, "Fallout4.esm");
            var mod = new Fallout4Mod(ModKey.FromNameAndExtension("Fallout4.esm"), Fallout4Release.Fallout4);
            mod.ModHeader.Flags |= Fallout4ModHeader.HeaderFlag.Localized;
            var terminal = mod.Terminals.AddNew("BareTerminal");
            terminal.ObjectBounds = new ObjectBounds();
            terminal.BodyTexts = [new TerminalBodyText { Text = new TranslatedString(Language.English, (string?)null) }];
            mod.WriteToBinary(esmPath);

            string noTables = Path.Combine(directory, "tables");
            Directory.CreateDirectory(noTables);
            foreach (string table in Directory.GetFiles(_stringsFolder))
                File.WriteAllBytes(Path.Combine(noTables, Path.GetFileName(table)), new byte[EmptyStringTableLength]);

            string output = await Load(noTables, "terminals", esmPath);

            Assert.Null(ConnectionQuery<string?>("SELECT text FROM terminal_body_texts"));
            Assert.Empty(Warnings(output));
        }

        [Fact]
        public async Task Load_LocalizedTerminalWhoseTextsHaveStringIdZero_StoresNullAndPrintsNoWarning()
        {
            string directory = Path.Combine(_directory.Path, "zero-ids");
            Directory.CreateDirectory(directory);
            string esmPath = Path.Combine(directory, "Fallout4.esm");
            var mod = new Fallout4Mod(ModKey.FromNameAndExtension("Fallout4.esm"), Fallout4Release.Fallout4);
            mod.ModHeader.Flags |= Fallout4ModHeader.HeaderFlag.Localized;
            AddLocalizedTerminal(mod, "ZeroIdTerminal");
            mod.WriteToBinary(esmPath);
            ClearStringIds(esmPath, "FULL", "NAM0", "WNAM", "BTXT", "ITXT", "RNAM", "UNAM");

            string output = await Load(_stringsFolder, "terminals", esmPath);

            Assert.Equal<string?>([null, null, null, null, null, null, null], StoredTerminalTexts());
            Assert.Empty(Warnings(output));
        }

        T ConnectionQuery<T>(string sql)
        {
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DatabasePath, Pooling = false }.ToString());
            return connection.QuerySingle<T>(sql);
        }

        string?[] StoredTerminalTexts()
        {
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = DatabasePath, Pooling = false }.ToString());
            return
            [
                connection.QuerySingle<string?>("SELECT name FROM terminals"),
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
