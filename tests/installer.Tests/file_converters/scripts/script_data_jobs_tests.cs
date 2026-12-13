using AssetConverter;
using AssetConverter.Pipeline;
using AssetConverter.Scripts;
using InstallerTests.Support;
using Dapper;
using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;
using Xunit;

namespace InstallerTests.FileConverters.Scripts
{
    // The script data jobs run as a table reload against a plugin built in memory with Mutagen and written as a real binary ESM.
    [Collection("Console redirection")]
    public sealed class ScriptDataJobsTests : IAsyncLifetime
    {
        private const int DeletedFlag = 0x20;

        private readonly Fallout4Mod _mod = new(ModKey.FromNameAndExtension("Scripted.esm"), Fallout4Release.Fallout4);
        private readonly Cell _cell;
        private SchemaDatabase _database = null!;

        public ScriptDataJobsTests()
        {
            _cell = new Cell(_mod) { EditorID = "Room", Flags = Cell.Flag.IsInteriorCell };
            var subBlock = new CellSubBlock { BlockNumber = 0 };
            subBlock.Cells.Add(_cell);
            var block = new CellBlock { BlockNumber = 0 };
            block.SubBlocks.Add(subBlock);
            _mod.Cells.Records.Add(block);
        }

        public async ValueTask InitializeAsync() => _database = await SchemaDatabase.CreateAsync();

        public ValueTask DisposeAsync()
        {
            _database.Dispose();
            return ValueTask.CompletedTask;
        }

        private static ScriptEntry Script(string name, params ScriptProperty[] properties)
        {
            var entry = new ScriptEntry { Name = name };
            entry.Properties.AddRange(properties);
            return entry;
        }

        private PlacedObject Place(string editorId, IMajorRecordGetter baseRecord, Action<PlacedObject>? configure = null)
        {
            var placed = new PlacedObject(_mod) { EditorID = editorId };
            placed.Base.FormKey = baseRecord.FormKey;
            configure?.Invoke(placed);
            _cell.Temporary.Add(placed);
            return placed;
        }

        private async Task<ScriptReadLog> RunAsync(Action<byte[]>? corrupt = null, TextWriter? output = null)
        {
            string path = Path.Combine(_database.DirectoryPath, _mod.ModKey.FileName);
            _mod.WriteToBinary(path);
            if (corrupt is not null)
            {
                var bytes = File.ReadAllBytes(path);
                corrupt(bytes);
                File.WriteAllBytes(path, bytes);
            }
            var log = new ScriptReadLog();
            using (FlowConsole.RedirectOut(output ?? TextWriter.Null))
                await new ESMLoader(_database.DatabasePath) { Memory = MemoryBudget.Unlimited() }
                    .ReloadTablesAsync(path, TableReloadPlan.ForJobs(ScriptDataJobs.Create(log)), TestContext.Current.CancellationToken);
            return log;
        }

        private IReadOnlyList<string> Attachments() => _database.Query<string>(
            "SELECT owner_form_key || '|' || owner_kind || '|' || IFNULL(alias_id, '-') || '|' || ord || '|' || script_name || '|' || flags FROM script_attachments ORDER BY owner_form_key, owner_kind, alias_id, ord");

        private IReadOnlyList<string> Fragments() => _database.Query<string>(
            "SELECT owner_form_key || '|' || kind || '|' || ord || '|' || IFNULL(stage, '-') || '|' || IFNULL(stage_index, '-') || '|' || IFNULL(fragment_index, '-') || '|' || IFNULL(flags, '-') || '|' || script_name || '|' || function_name FROM script_fragments ORDER BY owner_form_key, ord");

        [Fact]
        public async Task ABaseObjectAndItsPlacedReferenceKeepTheirOwnScriptsUnderTheirOwnKinds()
        {
            var lever = _mod.Activators.AddNew("Lever");
            lever.VirtualMachineAdapter = new VirtualMachineAdapter
            {
                Scripts = { Script("Default1StateActivator", new ScriptStringProperty { Name = "Anim", Data = "stage2" }), new ScriptEntry { Name = "Second", Flags = ScriptEntry.Flag.Inherited } },
            };
            var reference = Place("LeverRef", lever, placed => placed.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("MQ102PipboyTakeFurnitureScript") } });

            await RunAsync();

            Assert.Equal(
            [
                $"{lever.FormKey}|base|-|0|Default1StateActivator|0",
                $"{lever.FormKey}|base|-|1|Second|1",
                $"{reference.FormKey}|ref|-|0|MQ102PipboyTakeFurnitureScript|0",
            ], Attachments());
            Assert.Equal("""[{"name":"Anim","flags":1,"type":"string","value":"stage2"}]""",
                _database.QuerySingle<string>("SELECT properties FROM script_attachments WHERE script_name = 'Default1StateActivator'"));
        }

        [Fact]
        public async Task AQuestKeepsItsOwnScriptsItsAliasScriptsItsFragmentScriptAndItsStageFragments()
        {
            var quest = _mod.Quests.AddNew("MQ102");
            quest.VirtualMachineAdapter = new QuestAdapter
            {
                Scripts = { Script("MQ102Script") },
                Script = Script("Fragments:Quests:QF_MQ102", new ScriptIntProperty { Name = "Count", Data = 2 }),
                Fragments =
                {
                    new QuestScriptFragment { Stage = 10, StageIndex = 0, ScriptName = "Fragments:Quests:QF_MQ102", FragmentName = "Fragment_Stage_0010_Item_00" },
                    new QuestScriptFragment { Stage = 20, StageIndex = 1, ScriptName = "Fragments:Quests:QF_MQ102", FragmentName = "Fragment_Stage_0020_Item_01" },
                },
                Aliases =
                {
                    new QuestFragmentAlias { Property = new ScriptObjectProperty { Object = quest.ToLink<IFallout4MajorRecordGetter>(), Alias = 3 }, Scripts = { Script("AliasFirst"), Script("AliasSecond") } },
                },
            };

            await RunAsync();

            Assert.Equal(
            [
                $"{quest.FormKey}|alias|3|0|AliasFirst|0",
                $"{quest.FormKey}|alias|3|1|AliasSecond|0",
                $"{quest.FormKey}|fragment|-|0|Fragments:Quests:QF_MQ102|0",
                $"{quest.FormKey}|quest|-|0|MQ102Script|0",
            ], Attachments().Order(StringComparer.Ordinal));
            Assert.Equal(
            [
                $"{quest.FormKey}|quest_stage|0|10|0|-|-|Fragments:Quests:QF_MQ102|Fragment_Stage_0010_Item_00",
                $"{quest.FormKey}|quest_stage|1|20|1|-|-|Fragments:Quests:QF_MQ102|Fragment_Stage_0020_Item_01",
            ], Fragments());
        }

        [Fact]
        public async Task TerminalPerkPackageAndSceneFragmentsAreListedWithTheirIndexes()
        {
            var terminal = _mod.Terminals.AddNew("Term");
            terminal.VirtualMachineAdapter = new VirtualMachineAdapterIndexed
            {
                ScriptFragments = new ScriptFragmentsIndexed
                {
                    Script = Script("Fragments:Terminals:TERM_Term"),
                    Fragments = { new ScriptFragmentIndexed { FragmentIndex = 2, ScriptName = "Fragments:Terminals:TERM_Term", FragmentName = "Fragment_Terminal_02" } },
                },
            };
            var perk = _mod.Perks.AddNew("Perk");
            perk.VirtualMachineAdapter = new PerkAdapter
            {
                ScriptFragments = new PerkScriptFragments
                {
                    Script = Script("Fragments:Perks:PRK_Perk"),
                    Fragments = { new PerkScriptFragment { Index = 1, ScriptName = "Fragments:Perks:PRK_Perk", FragmentName = "Fragment_Entry_01" } },
                },
            };
            var package = _mod.Packages.AddNew("Pack");
            package.VirtualMachineAdapter = new PackageAdapter
            {
                ScriptFragments = new PackageScriptFragments
                {
                    Script = Script("Fragments:Packages:PF_Pack"),
                    OnBegin = new ScriptFragment { ScriptName = "Fragments:Packages:PF_Pack", FragmentName = "Fragment_Begin" },
                    OnChange = new ScriptFragment { ScriptName = "Fragments:Packages:PF_Pack", FragmentName = "Fragment_Change" },
                },
            };
            var quest = _mod.Quests.AddNew("SceneHost");
            var scene = new Scene(_mod) { EditorID = "Talk" };
            scene.VirtualMachineAdapter = new SceneAdapter
            {
                ScriptFragments = new SceneScriptFragments
                {
                    Script = Script("Fragments:Scenes:SF_Talk"),
                    OnEnd = new ScriptFragment { ScriptName = "Fragments:Scenes:SF_Talk", FragmentName = "Fragment_End" },
                    PhaseFragments = { new ScenePhaseFragment { Index = 4, Flags = ScenePhaseFragment.Flag.OnCompletion, ScriptName = "Fragments:Scenes:SF_Talk", FragmentName = "Fragment_Phase_04" } },
                },
            };
            quest.Scenes.Add(scene);

            await RunAsync();

            Assert.Equal(
            [
                $"{terminal.FormKey}|terminal|0|-|-|2|-|Fragments:Terminals:TERM_Term|Fragment_Terminal_02",
                $"{perk.FormKey}|perk|0|-|-|1|-|Fragments:Perks:PRK_Perk|Fragment_Entry_01",
                $"{package.FormKey}|package_begin|0|-|-|-|-|Fragments:Packages:PF_Pack|Fragment_Begin",
                $"{package.FormKey}|package_change|1|-|-|-|-|Fragments:Packages:PF_Pack|Fragment_Change",
                $"{scene.FormKey}|scene_end|0|-|-|-|-|Fragments:Scenes:SF_Talk|Fragment_End",
                $"{scene.FormKey}|scene_phase|1|-|-|4|2|Fragments:Scenes:SF_Talk|Fragment_Phase_04",
            ], Fragments());
            Assert.Equal(
                new[] { terminal.FormKey, perk.FormKey, package.FormKey, scene.FormKey }.Select(key => $"{key}|fragment").Order(StringComparer.Ordinal),
                _database.Query<string>("SELECT owner_form_key || '|' || owner_kind FROM script_attachments").Order(StringComparer.Ordinal));
        }

        // Mutagen writes a record flagged deleted without its subrecords, so the flag is set in the written bytes of a record that carries its scripts,
        // as a plugin that deletes a record without clearing it holds it.
        [Fact]
        public async Task DeletedRecordsAndReferencesWithoutABaseAreLeftOut()
        {
            var activator = _mod.Activators.AddNew("Gone");
            activator.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("OnDeleted") } };
            var kept = _mod.Activators.AddNew("Kept");
            kept.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("OnKept") } };
            Place("DeletedRef", kept, placed => placed.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("OnDeletedRef") } });
            var baseless = new PlacedObject(_mod) { EditorID = "Baseless", VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("OnBaseless") } } };
            _cell.Temporary.Add(baseless);

            var log = await RunAsync(bytes =>
            {
                MarkDeleted(bytes, "Gone");
                MarkDeleted(bytes, "DeletedRef");
            });

            Assert.Equal([$"{kept.FormKey}|base|-|0|OnKept|0"], Attachments());
            Assert.Empty(log.Unreadable);
        }

        // The record header (24 bytes) precedes the EDID subrecord (6 bytes of header) the record starts with; its flags are the third field.
        private static void MarkDeleted(byte[] bytes, string editorId)
        {
            const int RecordHeaderLength = 24;
            const int SubrecordHeaderLength = 6;
            const int FlagsOffset = 8;
            int name = bytes.AsSpan().IndexOf(System.Text.Encoding.ASCII.GetBytes(editorId + "\0"));
            BitConverter.GetBytes(DeletedFlag).CopyTo(bytes, name - SubrecordHeaderLength - RecordHeaderLength + FlagsOffset);
        }

        // Mutagen's writer turns a negative zero into a positive one, so the sign bit is set in the written bytes.
        [Fact]
        public async Task ANegativeZeroFloatReadFromTheBinaryKeepsItsSign()
        {
            var lever = _mod.Activators.AddNew("Lever");
            lever.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("S", new ScriptFloatProperty { Name = "F", Data = 0f }) } };
            // VMAD data: version, object format, script count, name "S", flags, property count, name "F", type, flags, then the float's last byte.
            const int FloatSignByteOffset = 20;

            await RunAsync(bytes => bytes[IndexOfFirstVmad(bytes) + 6 + FloatSignByteOffset] = 0x80);

            Assert.Equal("""[{"name":"F","flags":1,"type":"float","value":-0}]""",
                _database.QuerySingle<string>("SELECT properties FROM script_attachments"));
        }

        [Fact]
        public async Task ARecordWhoseScriptDataCannotBeReadIsReportedAndTheOthersAreStillWritten()
        {
            var broken = _mod.Activators.AddNew("Broken");
            broken.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("S", new ScriptStringProperty { Name = "P", Data = "x" }) } };
            var intact = _mod.Doors.AddNew("Intact");
            intact.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("Fine") } };
            // VMAD data: version, object format, script count, name "S", flags, property count, name "P", then the property type at offset 15.
            const int PropertyTypeOffset = 15;
            const byte UndefinedPropertyType = 0x63;

            var log = await RunAsync(bytes => bytes[IndexOfFirstVmad(bytes) + 6 + PropertyTypeOffset] = UndefinedPropertyType);

            var unreadable = Assert.Single(log.Unreadable);
            Assert.Equal((broken.FormKey.ToString(), "Broken"), (unreadable.FormKey, unreadable.EditorId));
            Assert.Equal([$"{intact.FormKey}|base|-|0|Fine|0"], Attachments());
        }

        private static int IndexOfFirstVmad(byte[] bytes)
        {
            ReadOnlySpan<byte> tag = "VMAD"u8;
            return bytes.AsSpan().IndexOf(tag);
        }

        [Fact]
        public async Task LinkedReferencesKeepTheirKeywordTargetAndOrder()
        {
            var keyword = _mod.Keywords.AddNew("LinkPipboy");
            var furniture = _mod.Furniture.AddNew("Chair");
            var target = Place("Target", furniture);
            var other = Place("Other", furniture);
            var source = Place("Source", furniture, placed =>
            {
                placed.LinkedReferences.Add(new LinkedReferences { KeywordOrReference = new FormLink<IKeywordLinkedReferenceGetter>(keyword.FormKey), Reference = target.ToLink<ILinkedReferenceGetter>() });
                placed.LinkedReferences.Add(new LinkedReferences { Reference = other.ToLink<ILinkedReferenceGetter>() });
            });

            await RunAsync();

            Assert.Equal(
            [
                $"{source.FormKey}|0|{keyword.FormKey}|{target.FormKey}",
                $"{source.FormKey}|1|-|{other.FormKey}",
            ], _database.Query<string>("SELECT ref_form_key || '|' || ord || '|' || IFNULL(keyword_form_key, '-') || '|' || target_form_key FROM linked_refs ORDER BY ord"));
        }

        [Fact]
        public async Task ALinkedReferenceWithoutATargetIsSkippedAndTheOrderStaysContiguous()
        {
            var keyword = _mod.Keywords.AddNew("LinkPipboy");
            var furniture = _mod.Furniture.AddNew("Chair");
            var target = Place("Target", furniture);
            var other = Place("Other", furniture);
            Place("Source", furniture, placed =>
            {
                placed.LinkedReferences.Add(new LinkedReferences { Reference = target.ToLink<ILinkedReferenceGetter>() });
                placed.LinkedReferences.Add(new LinkedReferences { KeywordOrReference = new FormLink<IKeywordLinkedReferenceGetter>(keyword.FormKey) });
                placed.LinkedReferences.Add(new LinkedReferences { Reference = other.ToLink<ILinkedReferenceGetter>() });
            });

            await RunAsync();

            Assert.Equal([$"0|{target.FormKey}", $"1|{other.FormKey}"],
                _database.Query<string>("SELECT ord || '|' || target_form_key FROM linked_refs ORDER BY ord"));
        }

        [Fact]
        public async Task EveryKeywordCarryingRecordListsItsKeywords()
        {
            var first = _mod.Keywords.AddNew("First");
            var second = _mod.Keywords.AddNew("Second");
            var activator = _mod.Activators.AddNew("Lever");
            activator.Keywords = [first.ToLink<IKeywordGetter>(), second.ToLink<IKeywordGetter>()];
            var item = _mod.MiscItems.AddNew("Toy");
            item.Keywords = [second.ToLink<IKeywordGetter>()];
            _mod.Activators.AddNew("Plain");

            await RunAsync();

            Assert.Equal(
                new[] { $"{activator.FormKey}|{first.FormKey}", $"{activator.FormKey}|{second.FormKey}", $"{item.FormKey}|{second.FormKey}" }.Order(StringComparer.Ordinal),
                _database.Query<string>("SELECT form_key || '|' || keyword_form_key FROM form_keywords").Order(StringComparer.Ordinal));
        }

        [Fact]
        public async Task ReloadingTheScriptTablesClearsNoRecordsRows()
        {
            _database.Execute("INSERT INTO records (form_key, record_type, editor_id, source_plugin) VALUES ('000001:Stale.esm', 'STAT', 'Kept', 'Stale.esm')");
            var printed = new StringWriter();

            await RunAsync(output: printed);

            Assert.Equal(1, _database.QuerySingle<long>("SELECT COUNT(*) FROM records WHERE form_key = '000001:Stale.esm'"));
            Assert.DoesNotContain("records rows", printed.ToString(), StringComparison.Ordinal);
        }

        [Fact]
        public async Task ARerunReplacesTheRowsOfTheTables()
        {
            var lever = _mod.Activators.AddNew("Lever");
            lever.VirtualMachineAdapter = new VirtualMachineAdapter { Scripts = { Script("Current") } };
            _database.Execute("INSERT INTO script_attachments VALUES ('000001:Stale.esm', 'base', NULL, 0, 'Stale', 0, '[]')");
            _database.Execute("INSERT INTO linked_refs VALUES ('000001:Stale.esm', 0, NULL, '000002:Stale.esm')");

            await RunAsync();
            await RunAsync();

            Assert.Equal([$"{lever.FormKey}|base|-|0|Current|0"], Attachments());
            Assert.Equal(0, _database.QuerySingle<long>("SELECT COUNT(*) FROM linked_refs"));
        }
    }
}
