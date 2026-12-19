using AssetConverter;
using AssetConverter.Pipeline;
using Dapper;
using InstallerTests.Archives;
using InstallerTests.Support;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Xunit;

namespace InstallerTests.Pipeline
{
    // scripts-only against a synthetic existing install: a game folder with a Fallout4.esm built by Mutagen, a misc and an interface archive
    // written by Ba2Builder, and an install whose database predates the script tables.
    [Collection("Console redirection")]
    public sealed class ScriptsCommandTests : IDisposable
    {
        private static readonly GameInputs Inputs = new("en", new string('c', 64));
        private static readonly byte[] PresentPex = TestBytes.Random(200, 5);

        private readonly StringWriter _output = new();
        private readonly StringWriter _errors = new();
        private readonly IDisposable _redirectOut;
        private readonly TempDirectory _root = new();
        private string _activatorKey = "";

        public ScriptsCommandTests() => _redirectOut = FlowConsole.RedirectOut(_output);

        public void Dispose()
        {
            _redirectOut.Dispose();
            EsmDatabaseConnections.ReleasePooled(Locations.DatabasePath);
            SqliteConnection.ClearAllPools();
            _root.Dispose();
        }

        private InstallLocations Locations => new(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"), Path.Combine(_root.Path, "settings"));

        private int Run() => ScriptsCommand.Run(Locations, MemoryBudget.Unlimited(), _errors, TestContext.Current.CancellationToken);

        private void WriteGame(bool withUnreadableRecord = false)
        {
            Directory.CreateDirectory(Locations.GameDataDirectory);
            Directory.CreateDirectory(Locations.SettingsDirectory);
            File.WriteAllText(Path.Combine(Locations.Fo4Location, "Fallout4_Default.ini"), "[General]\nsLanguage=en\n");

            var mod = new Fallout4Mod(ModKey.FromNameAndExtension("Fallout4.esm"), Fallout4Release.Fallout4);
            var activator = mod.Activators.AddNew("Lever");
            activator.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { new ScriptEntry { Name = "Present" }, new ScriptEntry { Name = "CC:Missing" } } };
            _activatorKey = activator.FormKey.ToString();
            if (withUnreadableRecord)
                activator.VirtualMachineAdapter.Scripts[0].Properties.Add(new ScriptStringProperty { Name = "P", Data = "x" });
            mod.WriteToBinary(Locations.GameEsm);
            if (withUnreadableRecord)
                BreakFirstPropertyType(Locations.GameEsm);

            File.WriteAllBytes(Path.Combine(Locations.GameDataDirectory, "Fallout4 - Misc.ba2"), Ba2Builder.Gnrl([new Ba2File(@"Scripts\Present.pex", PresentPex, Compress: true)]));
            File.WriteAllBytes(Path.Combine(Locations.GameDataDirectory, "Fallout4 - Interface.ba2"), Ba2Builder.Gnrl(
            [
                new Ba2File(@"STRINGS\Fallout4_en.STRINGS", [1], Compress: false),
                new Ba2File(@"STRINGS\Fallout4_en.DLSTRINGS", [2], Compress: false),
                new Ba2File(@"STRINGS\Fallout4_en.ILSTRINGS", [3], Compress: false),
            ]));
        }

        // VMAD data: version, object format, script count, name "Present", flags, property count, name "P", then the property type; 0x63 has no reader.
        private static void BreakFirstPropertyType(string path)
        {
            const int PropertyTypeOffset = 6 + 2 + 2 + 2 + 2 + 7 + 1 + 2 + 2 + 1;
            var bytes = File.ReadAllBytes(path);
            bytes[bytes.AsSpan().IndexOf("VMAD"u8) + PropertyTypeOffset] = 0x63;
            File.WriteAllBytes(path, bytes);
        }

        /// <summary>An install whose database has a statics row and none of the script tables, and whose marker lists every group but scripts.</summary>
        private void WriteInstallFromBeforeTheScripts()
        {
            Locations.CreateOutputDirectories();
            using (var manager = new DatabaseManager(Locations.DatabasePath))
            {
                manager.InitializeAsync(bulkLoad: false).GetAwaiter().GetResult();
                manager.Connection.Execute("DROP TABLE script_attachments; DROP TABLE script_fragments; DROP TABLE placed_linked_refs; DROP TABLE form_keywords");
                manager.Connection.Execute("INSERT INTO records (form_key, record_type, editor_id, source_plugin) VALUES ('000123:Fallout4.esm', 'STAT', 'Untouched', 'Fallout4.esm')");
                manager.Connection.Execute("INSERT INTO statics (form_key, editor_id) VALUES ('000123:Fallout4.esm', 'Untouched')");
            }
            EsmDatabaseConnections.ReleasePooled(Locations.DatabasePath);
            var revisions = AssetGroups.CurrentRevisions.Where(pair => pair.Key != AssetGroup.Scripts).ToDictionary(pair => pair.Key, pair => pair.Value);
            AssetVersionMarker.Write(Locations.OwnershipMarker, new InstalledAssets("1.0.0", revisions, Inputs));
            Directory.CreateDirectory(Locations.ScriptsOut);
            File.WriteAllText(Path.Combine(Locations.ScriptsOut, "stale.pex"), "old");
        }

        private T Scalar<T>(string sql)
        {
            using var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = Locations.DatabasePath, Pooling = false }.ToString());
            connection.Open();
            return connection.ExecuteScalar<T>(sql)!;
        }

        [Fact]
        public void Run_FillsTheScriptsAndTheirTablesOfAnExistingInstallAndTouchesNothingElse()
        {
            WriteGame();
            WriteInstallFromBeforeTheScripts();

            int exitCode = Run();

            Assert.Equal(InstallSession.ExitSucceeded, exitCode);
            Assert.Equal("", _errors.ToString());
            Assert.Equal(PresentPex, File.ReadAllBytes(Path.Combine(Locations.ScriptsOut, "present.pex")));
            Assert.False(File.Exists(Path.Combine(Locations.ScriptsOut, "stale.pex")));
            Assert.Equal(2, Scalar<long>($"SELECT COUNT(*) FROM script_attachments WHERE owner_form_key = '{_activatorKey}' AND owner_kind = 'base'"));
            Assert.Equal("Untouched", Scalar<string>("SELECT editor_id FROM statics WHERE form_key = '000123:Fallout4.esm'"));
            var marker = AssetVersionMarker.Read(Locations.OwnershipMarker)!;
            Assert.Equal(AssetGroups.CurrentRevisions.OrderBy(pair => pair.Key), marker.Revisions.OrderBy(pair => pair.Key));
            Assert.Equal(Inputs, marker.Inputs);
        }

        [Fact]
        public void Run_SummarizesTheFilesTheRowsAndTheAttachedScriptsWithoutACompiledFile()
        {
            WriteGame();
            WriteInstallFromBeforeTheScripts();

            Run();

            string summary = _output.ToString();
            Assert.Contains("Scripts: 1 .pex files written (200 bytes).", summary, StringComparison.Ordinal);
            Assert.Contains("  script_attachments: 2 rows", summary, StringComparison.Ordinal);
            Assert.Contains("    owner kind base: 2", summary, StringComparison.Ordinal);
            Assert.Contains("  2 distinct script names attached.", summary, StringComparison.Ordinal);
            Assert.Contains("  1 attached script names have no .pex file:\n    CC:Missing", summary.ReplaceLineEndings("\n"), StringComparison.Ordinal);
            Assert.Contains("  0 records whose script data could not be read.", summary, StringComparison.Ordinal);
        }

        [Fact]
        public void Run_ASecondRunLeavesTheSameFilesAndRows()
        {
            WriteGame();
            WriteInstallFromBeforeTheScripts();
            Run();

            int exitCode = Run();

            Assert.Equal(InstallSession.ExitSucceeded, exitCode);
            Assert.Equal(["present.pex"], Directory.EnumerateFiles(Locations.ScriptsOut, "*", SearchOption.AllDirectories).Select(Path.GetFileName));
            Assert.Equal(2, Scalar<long>("SELECT COUNT(*) FROM script_attachments"));
        }

        [Fact]
        public void Run_WithoutADatabase_FailsAndCreatesNone()
        {
            WriteGame();
            Locations.CreateOutputDirectories();

            int exitCode = Run();

            Assert.Equal(InstallSession.ExitFailed, exitCode);
            Assert.Contains("No database at", _errors.ToString(), StringComparison.Ordinal);
            Assert.False(File.Exists(Locations.DatabasePath));
        }

        [Fact]
        public void Run_AFailedExtractionLeavesTheGroupOutOfTheMarkerAndTheTablesAsTheyWere()
        {
            WriteGame();
            WriteInstallFromBeforeTheScripts();
            Run();
            File.WriteAllBytes(Path.Combine(Locations.GameDataDirectory, "Fallout4 - Misc.ba2"), [0x42, 0x54, 0x44, 0x58, 1, 2]);

            int exitCode = Run();

            Assert.Equal(InstallSession.ExitFailed, exitCode);
            Assert.StartsWith("ERROR: ", _errors.ToString(), StringComparison.Ordinal);
            Assert.DoesNotContain(AssetGroup.Scripts, AssetVersionMarker.Read(Locations.OwnershipMarker)!.Revisions.Keys);
            Assert.Equal(2, Scalar<long>("SELECT COUNT(*) FROM script_attachments"));
        }

        [Fact]
        public void Run_ARecordWhoseScriptDataCannotBeReadIsWarnedAboutAndGivesItsOwnExitCode()
        {
            WriteGame(withUnreadableRecord: true);
            WriteInstallFromBeforeTheScripts();

            int exitCode = Run();

            Assert.Equal(ScriptsCommand.ExitUnreadableRecords, exitCode);
            Assert.StartsWith("WARNING: 1 records whose script data could not be read", _errors.ToString(), StringComparison.Ordinal);
            Assert.Contains(AssetGroup.Scripts, AssetVersionMarker.Read(Locations.OwnershipMarker)!.Revisions.Keys);
            Assert.Equal(0, Scalar<long>("SELECT COUNT(*) FROM script_attachments"));
        }

        [Fact]
        public void Run_AFailureAfterTheTablesWereCreatedTakesTheNewTablesBack()
        {
            WriteGame();
            WriteInstallFromBeforeTheScripts();
            File.WriteAllBytes(Locations.GameEsm, [1, 2, 3, 4, 5, 6, 7, 8]);

            int exitCode = Run();

            Assert.Equal(InstallSession.ExitFailed, exitCode);
            Assert.StartsWith("ERROR: ", _errors.ToString(), StringComparison.Ordinal);
            Assert.Equal(0, Scalar<long>("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('script_attachments', 'script_fragments', 'placed_linked_refs', 'form_keywords')"));
            Assert.Equal("Untouched", Scalar<string>("SELECT editor_id FROM statics WHERE form_key = '000123:Fallout4.esm'"));
        }

        [Fact]
        public void WithdrawGroup_WhereTheMarkerHoldsNoReadableRecordLeavesItAsItIs()
        {
            Locations.CreateOutputDirectories();
            File.WriteAllText(Locations.OwnershipMarker, "not a marker\n");

            Locations.WithdrawGroup(AssetGroup.Scripts);

            Assert.Equal("not a marker\n", File.ReadAllText(Locations.OwnershipMarker));
        }

        [Fact]
        public void WithdrawGroup_WithoutAMarkerCreatesNone()
        {
            Directory.CreateDirectory(Locations.InstallRoot);
            Locations.WithdrawGroup(AssetGroup.Scripts);

            Assert.False(File.Exists(Locations.OwnershipMarker));
        }
    }
}
