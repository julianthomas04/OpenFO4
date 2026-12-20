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
    // The scene and dialogue tables. A real binary plugin built from Mutagen's in-memory records is loaded through the real loader;
    // every name, text and value in it is made up.
    public sealed class EsmLoadSceneTests : IDisposable
    {
        const long GetStageDone = 59;
        const long DialogueType = 0;
        const long PackageType = 1;
        const long TimerType = 2;
        const long StartSceneType = 4;
        const long LoopingFlag = 0x10000;
        const long AudioOutputOverrideFlag = 0x2000;

        readonly TempDirectory _directory = new();
        readonly string _dbPath;

        public EsmLoadSceneTests() => _dbPath = Path.Combine(_directory.Path, "data.db");

        public void Dispose()
        {
            EsmDatabaseConnections.ReleasePooled(_dbPath);
            _directory.Dispose();
        }

        async Task<SqliteConnection> LoadAsync(TinyPlugin plugin)
        {
            string esmPath = plugin.Write(_directory.Path);
            await new ESMLoader(_dbPath) { Memory = MemoryBudget.Unlimited() }.LoadESMAsync(esmPath, ct: TestContext.Current.CancellationToken);
            var connection = new SqliteConnection(new SqliteConnectionStringBuilder { DataSource = _dbPath, Pooling = false }.ToString());
            connection.Open();
            return connection;
        }

        static Quest AddQuest(TinyPlugin plugin, string editorId) => plugin.AddQuest(editorId, quest => quest.Data = new QuestData());

        static ConditionFloat StageDone(FormKey quest, int stage) => new()
        {
            Data = new FunctionConditionData
            {
                Function = Condition.Function.GetStageDone,
                ParameterOneRecord = new FormLink<IFallout4MajorRecordGetter>(quest),
                ParameterTwoNumber = stage,
            },
            CompareOperator = CompareOperator.EqualTo,
            ComparisonValue = 1f,
        };

        static ScenePhase Phase(string name, short onStart = -1, short onCompletion = -1) => new()
        {
            Name = name,
            EditorWidth = 350,
            PhaseSetParentQuestStage = new SceneSetParentQuestStage { OnBegin = onStart, OnEnd = onCompletion },
        };

        static SceneAction Action(uint index, SceneAction.TypeEnum type, int alias, uint phase) => new()
        {
            Type = new SceneActionTypicalType { Type = type },
            AliasID = alias,
            Index = index,
            StartPhase = phase,
            EndPhase = phase,
        };

        static string Flatten(Exception error) => error is AggregateException aggregate
            ? string.Join(" | ", aggregate.Flatten().InnerExceptions.Select(Flatten))
            : error.Message + (error.InnerException is null ? "" : " | " + Flatten(error.InnerException));

        [Fact]
        public async Task Scene_StoresFlagsBehaviourSettingsAndItsStagesWithMinusOneAsNull()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            var keyword = plugin.AddKeyword("SceneKeyword");
            plugin.AddScene(quest, "SceneFull", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                scene.Flags = Scene.Flag.ShowAllText | Scene.Flag.Interruptable;
                scene.LastActionIndex = 6;
                scene.SetParentQuestStage = new SceneSetParentQuestStage { OnBegin = -1, OnEnd = 55 };
                scene.VNAM = new byte[] { 3, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0 };
                scene.Notes = "Made up notes";
                scene.Keywords = new ExtendedList<IFormLinkGetter<IKeywordGetter>> { new FormLink<IKeywordGetter>(keyword.FormKey) };
                scene.Conditions.Add(StageDone(quest.FormKey, 7));
            });
            plugin.AddScene(quest, "SceneBare", scene => scene.Quest.SetTo(quest.FormKey));

            using var connection = await LoadAsync(plugin);
            var full = connection.QuerySingle("SELECT * FROM scenes WHERE form_key = @key", new { key = plugin["SceneFull"] });
            var bare = connection.QuerySingle("SELECT * FROM scenes WHERE form_key = @key", new { key = plugin["SceneBare"] });

            Assert.Equal((plugin["SceneQuest"], 0x14L, 6L, (long?)null, (long?)55, "Made up notes"),
                ((string)full.quest, (long)full.flags, (long)full.last_action_index, (long?)full.quest_stage_on_begin, (long?)full.quest_stage_on_end, (string)full.notes));
            Assert.Equal((3L, 2L, 1L, 0L), ((long)full.death_behavior, (long)full.combat_behavior, (long)full.player_dialogue_behavior, (long)full.observe_combat_behavior));
            Assert.Equal((0L, (long?)null, (long?)null, (long?)null), ((long)bare.flags, (long?)bare.quest_stage_on_end, (long?)bare.death_behavior, (long?)bare.last_action_index));
            Assert.Equal(plugin["SceneKeyword"], connection.ExecuteScalar<string>("SELECT keyword FROM scene_keywords WHERE scene = @key", new { key = plugin["SceneFull"] }));
            var condition = connection.QuerySingle("SELECT * FROM scene_conditions");
            Assert.Equal((plugin["SceneFull"], GetStageDone, plugin["SceneQuest"], 7L),
                ((string)condition.scene, (long)condition.function, (string)condition.param1_record, (long)condition.param2_num));
        }

        [Fact]
        public async Task Scene_WithAnActorBehaviourBlockOfAnotherLength_IsAnErrorNamingTheRecord()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            plugin.AddScene(quest, "SceneShortVnam", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                scene.VNAM = new byte[] { 3, 0, 0, 0 };
            });

            var error = await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin));

            Assert.Contains("SceneShortVnam", Flatten(error), StringComparison.Ordinal);
            Assert.Contains("VNAM", Flatten(error), StringComparison.Ordinal);
        }

        [Fact]
        public async Task Phases_KeepTheirOrderTheirStagesAndTheirStartAndCompletionConditionsApart()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            plugin.AddScene(quest, "ScenePhases", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                scene.Phases.Add(Phase("First"));
                var second = Phase("Second", onStart: 40);
                second.StartConditions.Add(StageDone(quest.FormKey, 10));
                second.CompletionConditions.Add(StageDone(quest.FormKey, 100));
                second.CompletionConditions.Add(StageDone(quest.FormKey, 101));
                scene.Phases.Add(second);
                scene.Phases.Add(Phase("Third", onCompletion: 60));
            });

            using var connection = await LoadAsync(plugin);
            var phases = connection.Query<(long Index, string Name, long? OnStart, long? OnCompletion)>(
                "SELECT phase_index, name, stage_on_start, stage_on_completion FROM scene_phases ORDER BY phase_index").ToList();
            var conditions = connection.Query<(long Phase, string Kind, long Ord, long Stage)>(
                "SELECT phase_index, kind, ord, param2_num FROM scene_phase_conditions ORDER BY kind, ord").ToList();

            Assert.Equal([(0L, "First", null, null), (1L, "Second", 40L, null), (2L, "Third", null, 60L)], phases);
            Assert.Equal([(1L, "completion", 0L, 100L), (1L, "completion", 1L, 101L), (1L, "start", 0L, 10L)], conditions);
        }

        [Fact]
        public async Task Actors_StoreTheirAliasFlagsAndBehaviourFlags()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            plugin.AddScene(quest, "SceneActors", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                scene.Actors.Add(new SceneActor { ID = 2, Flags = SceneActor.Flag.Optional, BehaviorFlags = SceneActor.BehaviorFlag.DeathEnd | SceneActor.BehaviorFlag.CombatEnd });
                scene.Actors.Add(new SceneActor { ID = 1 });
            });

            using var connection = await LoadAsync(plugin);

            Assert.Equal([(1L, 1L, 0L, 0L), (2L, 0L, 2L, 10L)],
                connection.Query<(long Alias, long Ord, long Flags, long Behaviour)>("SELECT alias_id, ord, flags, behaviour_flags FROM scene_actors ORDER BY alias_id").ToList());
        }

        [Fact]
        public async Task Actions_StoreTheFieldsOfTheirType()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            var topic = plugin.AddDialogTopic(quest, "SceneTopic", record => record.Quest.SetTo(quest.FormKey));
            var output = plugin.AddSoundOutputModel("SceneOutputModel", _ => { });
            var target = plugin.AddScene(quest, "SceneTarget", scene => scene.Quest.SetTo(quest.FormKey));
            plugin.AddScene(quest, "SceneActions", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                var dialogue = Action(1, SceneAction.TypeEnum.Dialog, alias: 2, phase: 1);
                dialogue.Flags = SceneAction.Flag.Looping;
                dialogue.Topic.SetTo(topic.FormKey);
                dialogue.LoopingMax = 30f;
                dialogue.LoopingMin = 20f;
                dialogue.AudioOutputOverride.SetTo(output.FormKey);
                var timer = Action(5, SceneAction.TypeEnum.Timer, alias: 1, phase: 0);
                timer.TimerMaxSeconds = 0.5f;
                timer.TimerMinSeconds = 0.25f;
                timer.SetParentQuestStage = 30;
                var entry = new StartScene
                {
                    PhaseIndex = 1,
                    Scene = new FormLinkNullable<ISceneGetter>(target.FormKey),
                    Conditions = new ExtendedList<Condition> { StageDone(quest.FormKey, 9) },
                };
                var start = new SceneAction { Type = new SceneActionStartScene(), AliasID = 2, Index = 6, StartPhase = 3, EndPhase = 3, StartScenes = new ExtendedList<StartScene> { entry } };
                scene.Actions.Add(dialogue);
                scene.Actions.Add(timer);
                scene.Actions.Add(start);
            });

            using var connection = await LoadAsync(plugin);
            var actions = connection.Query("SELECT * FROM scene_actions WHERE scene = @key", new { key = plugin["SceneActions"] })
                .ToDictionary(row => (long)row.ord);
            var dialogueRow = actions[0];
            var timerRow = actions[1];
            var startRow = actions[2];
            var startScene = connection.QuerySingle("SELECT * FROM scene_action_start_scenes");
            var startCondition = connection.QuerySingle("SELECT * FROM scene_action_start_scene_conditions");

            Assert.Equal((DialogueType, 2L, 1L, 1L, LoopingFlag, plugin["SceneTopic"], 30.0, 20.0, plugin["SceneOutputModel"]),
                ((long)dialogueRow.type, (long)dialogueRow.alias_id, (long)dialogueRow.start_phase, (long)dialogueRow.end_phase, (long)dialogueRow.flags,
                 (string)dialogueRow.topic, (double)dialogueRow.loop_max, (double)dialogueRow.loop_min, (string)dialogueRow.audio_output_override));
            Assert.Equal((TimerType, 0.5, 0.25, 30L, (string?)null), ((long)timerRow.type, (double)timerRow.timer_max, (double)timerRow.timer_min, (long)timerRow.timer_stage, (string?)timerRow.topic));
            Assert.Equal((StartSceneType, 2L, plugin["SceneTarget"], 1L), ((long)startRow.type, (long)startScene.action_ord, (string)startScene.target_scene, (long)startScene.phase_index));
            Assert.Equal((2L, 0L, 0L, 9L), ((long)startCondition.action_ord, (long)startCondition.start_ord, (long)startCondition.ord, (long)startCondition.param2_num));
        }

        static List<(long Ord, long Index, long Type, long Alias, long StartPhase, long EndPhase)> StoredActions(SqliteConnection connection) =>
            connection.Query<(long, long, long, long, long, long)>(
                "SELECT ord, action_index, type, alias_id, start_phase, end_phase FROM scene_actions ORDER BY ord").ToList();

        static SceneAction Spanning(uint index, SceneAction.TypeEnum type, int alias, uint startPhase, uint endPhase)
        {
            var action = Action(index, type, alias, startPhase);
            action.EndPhase = endPhase;
            return action;
        }

        // The shapes below are those of Fallout4.esm scenes whose actions share an INAM index.
        [Fact]
        public async Task Actions_SharingAnIndexInDifferentPhases_AreBothStoredUnderTheirPlaceInTheRecord()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            var topic = plugin.AddDialogTopic(quest, "SceneTopic", record => record.Quest.SetTo(quest.FormKey));
            plugin.AddScene(quest, "SceneSharedIndex", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                var dialogue = Action(8, SceneAction.TypeEnum.Dialog, alias: 0, phase: 2);
                dialogue.Topic.SetTo(topic.FormKey);
                var package = Action(8, SceneAction.TypeEnum.Package, alias: 0, phase: 0);
                package.NpcHeadtrackingActorIds = new ExtendedList<int> { 16 };
                scene.Actions.Add(dialogue);
                scene.Actions.Add(package);
            });

            using var connection = await LoadAsync(plugin);

            Assert.Equal([(0L, 8L, DialogueType, 0L, 2L, 2L), (1L, 8L, PackageType, 0L, 0L, 0L)], StoredActions(connection));
            Assert.Equal(plugin["SceneTopic"], connection.ExecuteScalar<string>("SELECT topic FROM scene_actions WHERE ord = 0"));
            Assert.Null(connection.ExecuteScalar<string?>("SELECT topic FROM scene_actions WHERE ord = 1"));
            Assert.Equal([(1L, 16L)], connection.Query<(long, long)>("SELECT action_ord, alias_id FROM scene_action_aliases").ToList());
        }

        [Fact]
        public async Task Actions_SharingAnIndexInTheSamePhase_AreBothStored()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            plugin.AddScene(quest, "SceneSamePhase", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                scene.Actions.Add(Action(4, SceneAction.TypeEnum.Dialog, alias: 0, phase: 0));
                scene.Actions.Add(Spanning(4, SceneAction.TypeEnum.Package, alias: 0, startPhase: 0, endPhase: 2));
            });

            using var connection = await LoadAsync(plugin);

            Assert.Equal([(0L, 4L, DialogueType, 0L, 0L, 0L), (1L, 4L, PackageType, 0L, 0L, 2L)], StoredActions(connection));
        }

        [Fact]
        public async Task Actions_SharingAnIndexThreeTimes_AreAllStored()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            plugin.AddScene(quest, "SceneTriple", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                scene.Actions.Add(new SceneAction { Type = new SceneActionStartScene(), AliasID = 1, Index = 9, StartPhase = 9, EndPhase = 9 });
                scene.Actions.Add(Spanning(9, SceneAction.TypeEnum.Package, alias: 1, startPhase: 2, endPhase: 6));
                scene.Actions.Add(Action(9, SceneAction.TypeEnum.Dialog, alias: 15, phase: 3));
            });

            using var connection = await LoadAsync(plugin);

            Assert.Equal([(0L, 9L, StartSceneType, 1L, 9L, 9L), (1L, 9L, PackageType, 1L, 2L, 6L), (2L, 9L, DialogueType, 15L, 3L, 3L)], StoredActions(connection));
        }

        [Fact]
        public async Task StartSceneEntries_OfAStartSceneActionSharingItsIndexWithAnEarlierDialogue_BelongToTheStartSceneAction()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            var target = plugin.AddScene(quest, "SceneTarget", scene => scene.Quest.SetTo(quest.FormKey));
            plugin.AddScene(quest, "SceneStartAfterDialogue", scene =>
            {
                scene.Quest.SetTo(quest.FormKey);
                scene.Actions.Add(Action(9, SceneAction.TypeEnum.Dialog, alias: 9, phase: 3));
                var entry = new StartScene
                {
                    Scene = new FormLinkNullable<ISceneGetter>(target.FormKey),
                    Conditions = new ExtendedList<Condition> { StageDone(quest.FormKey, 9) },
                };
                scene.Actions.Add(new SceneAction { Type = new SceneActionStartScene(), AliasID = 9, Index = 9, StartPhase = 4, EndPhase = 4, StartScenes = new ExtendedList<StartScene> { entry } });
            });

            using var connection = await LoadAsync(plugin);
            var key = new { key = plugin["SceneStartAfterDialogue"] };

            Assert.Equal((1L, plugin["SceneTarget"]), connection.QuerySingle<(long, string)>("SELECT action_ord, target_scene FROM scene_action_start_scenes WHERE scene = @key", key));
            Assert.Equal((1L, 0L), connection.QuerySingle<(long, long)>("SELECT action_ord, start_ord FROM scene_action_start_scene_conditions WHERE scene = @key", key));
        }

        [Fact]
        public async Task UnsupportedData_InSeveralRecords_IsOneErrorNamingEveryRecord()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "SceneQuest");
            foreach (string editorId in new[] { "SceneShortVnamOne", "SceneShortVnamTwo" })
                plugin.AddScene(quest, editorId, scene =>
                {
                    scene.Quest.SetTo(quest.FormKey);
                    scene.VNAM = new byte[] { 3, 0, 0, 0 };
                });

            var error = await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin));

            Assert.Contains("SceneShortVnamOne", Flatten(error), StringComparison.Ordinal);
            Assert.Contains("SceneShortVnamTwo", Flatten(error), StringComparison.Ordinal);
        }

        [Fact]
        public async Task TopicInfos_KeepTheirOrderFlagsConditionsAndResponsesWithTheInfoSpeakerOutputOverrideAndStopOnSceneEnd()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "DialogQuest");
            var speaker = plugin.AddNpc("InfoSpeaker");
            var output = plugin.AddSoundOutputModel("InfoOutputModel", _ => { });
            var topic = plugin.AddDialogTopic(quest, "TopicOrdered", record => record.Quest.SetTo(quest.FormKey));
            var first = plugin.AddDialogResponses(topic, "InfoFirst");
            first.Flags = new DialogResponseFlags { Flags = DialogResponses.Flag.Random | (DialogResponses.Flag)AudioOutputOverrideFlag };
            first.Speaker.SetTo(speaker.FormKey);
            first.AudioOutputOverride.SetTo(output.FormKey);
            first.Conditions.Add(StageDone(quest.FormKey, 100));
            first.Responses.Add(new DialogResponse { ResponseNumber = 1, Text = "Made up line one" });
            first.Responses.Add(new DialogResponse { ResponseNumber = 2, Text = "Made up line two", StopOnSceneEnd = true });
            plugin.AddDialogResponses(topic, "InfoSecond");

            using var connection = await LoadAsync(plugin);
            var infos = connection.Query<(string Info, long Ord, long Flags)>("SELECT form_key, ord, flags FROM topic_infos ORDER BY ord").ToList();
            var responses = connection.Query<(long Number, long Ord, string Text, string Speaker, string Output, bool StopOnSceneEnd)>(
                "SELECT response_number, ord, text, speaker, output_override, stop_on_scene_end FROM info_responses WHERE info = @key ORDER BY ord", new { key = plugin["InfoFirst"] }).ToList();
            var condition = connection.QuerySingle("SELECT * FROM topic_info_conditions");

            Assert.Equal([(plugin["InfoFirst"], 0L, 0x2L | AudioOutputOverrideFlag), (plugin["InfoSecond"], 1L, 0L)], infos);
            Assert.Equal([(1L, 0L, "Made up line one", plugin["InfoSpeaker"], plugin["InfoOutputModel"], false), (2L, 1L, "Made up line two", plugin["InfoSpeaker"], plugin["InfoOutputModel"], true)], responses);
            Assert.Equal((plugin["InfoFirst"], GetStageDone, 100L), ((string)condition.info, (long)condition.function, (long)condition.param2_num));
            Assert.Equal(0, connection.ExecuteScalar<long>("SELECT COUNT(*) FROM info_responses WHERE info = @key", new { key = plugin["InfoSecond"] }));
        }

        [Fact]
        public async Task Info_WithARepeatedResponseNumber_IsAnErrorNamingTheInfo()
        {
            var plugin = new TinyPlugin();
            var quest = AddQuest(plugin, "DialogQuest");
            var topic = plugin.AddDialogTopic(quest, "TopicRepeated", record => record.Quest.SetTo(quest.FormKey));
            var info = plugin.AddDialogResponses(topic, "InfoRepeatedResponse");
            info.Responses.Add(new DialogResponse { ResponseNumber = 1 });
            info.Responses.Add(new DialogResponse { ResponseNumber = 1 });

            var error = await Assert.ThrowsAnyAsync<Exception>(() => LoadAsync(plugin));

            Assert.Contains("InfoRepeatedResponse", Flatten(error), StringComparison.Ordinal);
        }
    }
}
