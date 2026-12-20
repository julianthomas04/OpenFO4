using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Noggog;

namespace AssetConverter
{
    /// <summary>
    /// SCEN, as the record holds it: the scene, its phases, actors, actions and conditions. Field meanings follow xEdit's
    /// wbDefinitionsFO4.pas (RegisterRecordDef SCEN); a quest stage of -1 in an SCQS means none and is stored as NULL.
    /// </summary>
    internal sealed class SceneProcessor : BaseRecordProcessor<ISceneGetter>
    {
        internal static readonly string[] Tables =
        [
            "scenes", "scene_keywords", "scene_conditions", "scene_actors", "scene_phases", "scene_phase_conditions", "scene_actions",
            "scene_action_packages", "scene_action_aliases", "scene_action_responses", "scene_action_start_scenes",
            "scene_action_start_scene_conditions",
        ];

        private const int VnamBehaviorCount = 4;

        protected override async Task ProcessSpecificRecordAsync(ISceneGetter record, string formKey, SqliteConnection conn, SqliteTransaction transaction)
        {
            string subject = $"SCEN {formKey} ({record.EditorID})";
            await InsertSceneAsync(record, formKey, subject, conn, transaction);
            await conn.ExecuteAsync(
                "INSERT OR REPLACE INTO scene_keywords (scene, ord, keyword) VALUES (@Scene, @Ord, @Keyword)",
                (record.Keywords ?? []).Select((keyword, ord) => new
                {
                    Scene = formKey,
                    Ord = ord,
                    Keyword = LinkKey.Text(keyword) ?? throw new UnsupportedEsmDataException($"{subject}: keyword {ord} is a null link."),
                }).ToList(), transaction);
            await ConditionTable.InsertAsync(conn, transaction, "scene_conditions", "scene", formKey, record.Conditions, subject);
            await InsertActorsAsync(record, formKey, subject, conn, transaction);
            await InsertPhasesAsync(record, formKey, subject, conn, transaction);
            await InsertActionsAsync(record, formKey, subject, conn, transaction);
        }

        private static Task<int> InsertSceneAsync(ISceneGetter record, string formKey, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            var behaviors = Behaviors(record.VNAM, subject);
            return conn.ExecuteAsync(
                @"INSERT OR REPLACE INTO scenes
                    (form_key, editor_id, quest, flags, last_action_index, quest_stage_on_begin, quest_stage_on_end, template_scene,
                     camera_distance, dialogue_distance, fov_override, death_behavior, combat_behavior, player_dialogue_behavior,
                     observe_combat_behavior, notes, xnam_index)
                  VALUES (@FormKey, @EditorId, @Quest, @Flags, @LastActionIndex, @OnBegin, @OnEnd, @Template, @CameraDistance,
                          @DialogueDistance, @FovOverride, @Death, @Combat, @PlayerDialogue, @ObserveCombat, @Notes, @XnamIndex)",
                new
                {
                    FormKey = formKey,
                    EditorId = record.EditorID,
                    Quest = LinkKey.Text(record.Quest),
                    Flags = (long)(record.Flags ?? 0),
                    LastActionIndex = (long?)record.LastActionIndex,
                    OnBegin = Stage(record.SetParentQuestStage?.OnBegin),
                    OnEnd = Stage(record.SetParentQuestStage?.OnEnd),
                    Template = LinkKey.Text(record.Template),
                    CameraDistance = record.CameraDistanceOverride,
                    DialogueDistance = record.DialogueDistanceOverride,
                    record.FovOverride,
                    Death = behaviors?[0],
                    Combat = behaviors?[1],
                    PlayerDialogue = behaviors?[2],
                    ObserveCombat = behaviors?[3],
                    record.Notes,
                    XnamIndex = (long?)record.Index,
                }, transaction);
        }

        /// <summary>VNAM "Actor Behavior Settings": four u32 members (Death, Combat, Player Dialogue, Observe Combat).</summary>
        private static long[]? Behaviors(ReadOnlyMemorySlice<byte>? vnam, string subject)
        {
            if (vnam is not { } bytes)
                return null;
            if (bytes.Length != VnamBehaviorCount * sizeof(uint))
                throw new UnsupportedEsmDataException($"{subject}: VNAM has {bytes.Length} bytes, the actor behaviour settings are {VnamBehaviorCount * sizeof(uint)}.");
            return [.. Enumerable.Range(0, VnamBehaviorCount).Select(i => (long)BitConverter.ToUInt32(bytes.Slice(i * sizeof(uint), sizeof(uint))))];
        }

        private static long? Stage(short? stage) => stage is null or -1 ? null : stage;

        private static Task<int> InsertActorsAsync(ISceneGetter record, string formKey, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            DistinctKeys.Require(record.Actors.Select(actor => (long)actor.ID), subject, "actor alias");
            return conn.ExecuteAsync(
                "INSERT INTO scene_actors (scene, alias_id, ord, flags, behaviour_flags) VALUES (@Scene, @AliasId, @Ord, @Flags, @BehaviourFlags)",
                record.Actors.Select((actor, ord) => new
                {
                    Scene = formKey,
                    AliasId = (long)actor.ID,
                    Ord = ord,
                    Flags = (long)actor.Flags,
                    BehaviourFlags = (long)actor.BehaviorFlags,
                }).ToList(), transaction);
        }

        private static async Task InsertPhasesAsync(ISceneGetter record, string formKey, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            foreach (var (phase, index) in record.Phases.Select((phase, index) => (phase, index)))
            {
                await conn.ExecuteAsync(
                    @"INSERT INTO scene_phases (scene, phase_index, name, editor_width, flags, stage_on_start, stage_on_completion)
                      VALUES (@Scene, @PhaseIndex, @Name, @EditorWidth, @Flags, @OnStart, @OnCompletion)",
                    new
                    {
                        Scene = formKey,
                        PhaseIndex = index,
                        phase.Name,
                        EditorWidth = (long?)phase.EditorWidth,
                        Flags = (long)(phase.Flags ?? 0),
                        OnStart = Stage(phase.PhaseSetParentQuestStage?.OnBegin),
                        OnCompletion = Stage(phase.PhaseSetParentQuestStage?.OnEnd),
                    }, transaction);
                string phaseSubject = $"{subject} phase {index}";
                await InsertPhaseConditionsAsync(conn, transaction, formKey, index, "start", phase.StartConditions, phaseSubject);
                await InsertPhaseConditionsAsync(conn, transaction, formKey, index, "completion", phase.CompletionConditions, phaseSubject);
            }
        }

        private static Task InsertPhaseConditionsAsync(SqliteConnection conn, SqliteTransaction transaction, string scene, int phaseIndex,
            string kind, IReadOnlyList<IConditionGetter>? conditions, string subject) =>
            ConditionTable.InsertAsync(conn, transaction, "scene_phase_conditions",
                [("scene", scene), ("phase_index", phaseIndex), ("kind", kind)], conditions, $"{subject} {kind}");

        private static async Task InsertActionsAsync(ISceneGetter record, string formKey, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            foreach (var (action, ord) in record.Actions.Select((action, ord) => (action, ord)))
            {
                string actionSubject = $"{subject} action {ord}";
                await InsertActionAsync(action, formKey, ord, actionSubject, conn, transaction);
                await InsertActionListsAsync(action, formKey, ord, actionSubject, conn, transaction);
                await InsertStartScenesAsync(action, formKey, ord, actionSubject, conn, transaction);
            }
        }

        private static long ActionIndex(ISceneActionGetter action, string subject) =>
            action.Index ?? throw new UnsupportedEsmDataException($"{subject}: the action has no INAM index.");

        /// <summary>ANAM. Mutagen reads the Start Scene type (4) into its own class and every other type into the typical class.</summary>
        private static long ActionType(ISceneActionGetter action, string subject) => action.Type switch
        {
            ISceneActionStartSceneGetter => 4,
            ISceneActionTypicalTypeGetter typical => (long)typical.Type,
            null => throw new UnsupportedEsmDataException($"{subject}: the action has no ANAM type."),
            var other => throw new UnsupportedEsmDataException($"{subject}: the action type {other.GetType().Name} has no ANAM value the database knows."),
        };

        private static Task<int> InsertActionAsync(ISceneActionGetter action, string formKey, int ord, string subject, SqliteConnection conn, SqliteTransaction transaction) =>
            conn.ExecuteAsync(
                @"INSERT INTO scene_actions
                    (scene, action_index, ord, type, name, alias_id, flags, start_phase, end_phase, topic, loop_max, loop_min, fov_on_player,
                     camera_rate, emotion_type, emotion_value, dialogue_subtype, audio_output_override, anim_arch_type, timer_max, timer_min,
                     timer_stage, target_alias, play_sound, start_scene_topic, end_scene_say_greeting)
                  VALUES (@Scene, @ActionIndex, @Ord, @Type, @Name, @AliasId, @Flags, @StartPhase, @EndPhase, @Topic, @LoopMax, @LoopMin,
                          @FovOnPlayer, @CameraRate, @EmotionType, @EmotionValue, @DialogueSubtype, @AudioOutputOverride, @AnimArchType,
                          @TimerMax, @TimerMin, @TimerStage, @TargetAlias, @PlaySound, @StartSceneTopic, @EndSceneSayGreeting)",
                new
                {
                    Scene = formKey,
                    ActionIndex = ActionIndex(action, subject),
                    Ord = ord,
                    Type = ActionType(action, subject),
                    action.Name,
                    AliasId = (long)(action.AliasID ?? throw new UnsupportedEsmDataException($"{subject}: the action has no ALID actor.")),
                    Flags = (long)(action.Flags ?? 0),
                    StartPhase = (long)(action.StartPhase ?? throw new UnsupportedEsmDataException($"{subject}: the action has no SNAM start phase.")),
                    EndPhase = (long)(action.EndPhase ?? throw new UnsupportedEsmDataException($"{subject}: the action has no ENAM end phase.")),
                    Topic = LinkKey.Text(action.Topic),
                    LoopMax = action.LoopingMax,
                    LoopMin = action.LoopingMin,
                    FovOnPlayer = action.Camera?.FovOnPlayerCamera,
                    CameraRate = action.Camera?.RateOfCameraChange,
                    EmotionType = (long?)action.Emotion,
                    EmotionValue = (long?)action.EmotionValue,
                    DialogueSubtype = LinkKey.Text(action.DialogueSubtype),
                    AudioOutputOverride = LinkKey.Text(action.AudioOutputOverride),
                    AnimArchType = LinkKey.Text(action.AnimArchType),
                    TimerMax = action.TimerMaxSeconds,
                    TimerMin = action.TimerMinSeconds,
                    TimerStage = Stage(action.SetParentQuestStage),
                    TargetAlias = (long?)action.DialogueTargetActorId,
                    PlaySound = action.Type is ISceneActionTypicalTypeGetter typical ? LinkKey.Text(typical.PlaySound) : null,
                    StartSceneTopic = action.STSC?.ToArray(),
                    EndSceneSayGreeting = action.Type is ISceneActionStartSceneGetter start && start.EndSceneSayGreeting == true ? 1L : (long?)null,
                }, transaction);

        private static async Task InsertActionListsAsync(ISceneActionGetter action, string formKey, int actionOrd, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            await conn.ExecuteAsync(
                "INSERT INTO scene_action_packages (scene, action_ord, ord, package) VALUES (@Scene, @ActionOrd, @Ord, @Package)",
                action.Packages.Select((package, ord) => new
                {
                    Scene = formKey,
                    ActionOrd = actionOrd,
                    Ord = ord,
                    Package = LinkKey.Text(package) ?? throw new UnsupportedEsmDataException($"{subject}: package {ord} is a null link."),
                }).ToList(), transaction);

            var aliases = (action.PlayerHeadTrackingActorIds ?? []).Select((alias, ord) => (Role: "player_headtrack", Ord: ord, Alias: alias))
                .Concat((action.NpcHeadtrackingActorIds ?? []).Select((alias, ord) => (Role: "npc_headtrack", Ord: ord, Alias: alias)));
            await conn.ExecuteAsync(
                "INSERT INTO scene_action_aliases (scene, action_ord, role, ord, alias_id) VALUES (@Scene, @ActionOrd, @Role, @Ord, @AliasId)",
                aliases.Select(entry => new { Scene = formKey, ActionOrd = actionOrd, entry.Role, entry.Ord, AliasId = (long)entry.Alias }).ToList(), transaction);

            await conn.ExecuteAsync(
                "INSERT INTO scene_action_responses (scene, action_ord, slot, topic, subtype) VALUES (@Scene, @ActionOrd, @Slot, @Topic, @Subtype)",
                ResponseSlots(action)
                    .Where(slot => !slot.Topic.IsNull || !slot.Subtype.IsNull)
                    .Select(slot => new { Scene = formKey, ActionOrd = actionOrd, slot.Slot, Topic = LinkKey.Text(slot.Topic), Subtype = LinkKey.Text(slot.Subtype) })
                    .ToList(), transaction);
        }

        private static IEnumerable<(string Slot, IFormLinkGetter Topic, IFormLinkGetter Subtype)> ResponseSlots(ISceneActionGetter action) =>
        [
            ("player_positive", action.PlayerPositiveResponse, action.PlayerPositiveSubtype),
            ("player_negative", action.PlayerNegativeResponse, action.PlayerNegativeSubtype),
            ("player_neutral", action.PlayerNeutralResponse, action.PlayerNeutralSubtype),
            ("player_question", action.PlayerQuestionResponse, action.PlayerQuestionSubtype),
            ("npc_positive", action.NpcPositiveResponse, action.NpcPositiveSubtype),
            ("npc_negative", action.NpcNegativeResponse, action.NpcNegativeSubtype),
            ("npc_neutral", action.NpcNeutralResponse, action.NpcNeutralSubtype),
            ("npc_question", action.NpcQuestionResponse, action.NpcQuestionSubtype),
        ];

        private static async Task InsertStartScenesAsync(ISceneActionGetter action, string formKey, int actionOrd, string subject, SqliteConnection conn, SqliteTransaction transaction)
        {
            foreach (var (start, ord) in (action.StartScenes ?? []).Select((start, ord) => (start, ord)))
            {
                await conn.ExecuteAsync(
                    @"INSERT INTO scene_action_start_scenes (scene, action_ord, ord, target_scene, phase_index, start_phase_name)
                      VALUES (@Scene, @ActionOrd, @Ord, @TargetScene, @PhaseIndex, @StartPhaseName)",
                    new
                    {
                        Scene = formKey,
                        ActionOrd = actionOrd,
                        Ord = ord,
                        TargetScene = LinkKey.Text(start.Scene),
                        PhaseIndex = (long?)start.PhaseIndex,
                        StartPhaseName = start.StartPhaseForScene,
                    }, transaction);
                await ConditionTable.InsertAsync(conn, transaction, "scene_action_start_scene_conditions",
                    [("scene", formKey), ("action_ord", actionOrd), ("start_ord", ord)], start.Conditions, $"{subject} start scene {ord}");
            }
        }
    }
}
