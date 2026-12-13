using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins.Records;

namespace AssetConverter.Scripts
{
    /// <summary>One script on an owner: a <c>script_attachments</c> row.</summary>
    internal sealed record ScriptAttachmentRow(string Owner, string OwnerKind, int? AliasId, int Order, string ScriptName, int Flags, string Properties)
    {
        public object?[] Values() => [Owner, OwnerKind, AliasId, Order, ScriptName, Flags, Properties];
    }

    /// <summary>One fragment function of an owner: a <c>script_fragments</c> row.</summary>
    internal sealed record ScriptFragmentRow(string Owner, string Kind, int Order, int? Stage, int? StageIndex, int? FragmentIndex, int? Flags, string ScriptName, string FunctionName)
    {
        public object?[] Values() => [Owner, Kind, Order, Stage, StageIndex, FragmentIndex, Flags, ScriptName, FunctionName];
    }

    /// <summary>The values of <c>script_attachments.owner_kind</c>.</summary>
    internal static class ScriptOwnerKind
    {
        /// <summary>A placed reference (REFR, ACHR) and its own scripts.</summary>
        public const string Ref = "ref";

        /// <summary>A quest's own scripts.</summary>
        public const string Quest = "quest";

        /// <summary>The scripts of one alias of a quest; the row's alias id names the alias.</summary>
        public const string Alias = "alias";

        /// <summary>The script holding the fragment functions of a quest, scene, package, perk, dialogue info or terminal.</summary>
        public const string Fragment = "fragment";

        /// <summary>The own scripts of every other record: base objects, actors, magic effects, scenes, packages, perks, dialogue infos, terminals.</summary>
        public const string Base = "base";
    }

    /// <summary>The values of <c>script_fragments.kind</c>.</summary>
    internal static class ScriptFragmentKind
    {
        public const string QuestStage = "quest_stage";
        public const string Perk = "perk";
        public const string Terminal = "terminal";
        public const string PackageBegin = "package_begin";
        public const string PackageEnd = "package_end";
        public const string PackageChange = "package_change";
        public const string SceneBegin = "scene_begin";
        public const string SceneEnd = "scene_end";
        public const string ScenePhase = "scene_phase";
        public const string InfoBegin = "info_begin";
        public const string InfoEnd = "info_end";
    }

    /// <summary>
    /// The script data of one record as Mutagen reads it from its VMAD: the attached scripts with their properties and the fragment functions.
    /// Reading a property is what makes Mutagen's overlay parse the record's VMAD, so a malformed one throws from here.
    /// </summary>
    internal sealed class ScriptRecord
    {
        private readonly string _owner;
        private readonly List<ScriptAttachmentRow> _attachments = [];
        private readonly List<ScriptFragmentRow> _fragments = [];

        private ScriptRecord(string owner) => _owner = owner;

        public IReadOnlyList<ScriptAttachmentRow> Attachments => _attachments;

        public IReadOnlyList<ScriptFragmentRow> Fragments => _fragments;

        /// <summary>Whether the record's scripts belong in the tables: placed references only as far as they are placed_objects rows, other records unless deleted.</summary>
        public static bool IsKept(IMajorRecordGetter record) => record is IPlacedGetter placed
            ? PlacedReferences.IsKept(placed)
            : (record.MajorRecordFlagsRaw & RecordFlags.Deleted) == 0;

        public static ScriptRecord Read(IHaveVirtualMachineAdapterGetter record)
        {
            var script = new ScriptRecord(record.FormKey.ToString());
            if (record.VirtualMachineAdapter is not { } adapter) return script;

            string ownKind = record switch
            {
                IPlacedGetter => ScriptOwnerKind.Ref,
                IQuestGetter => ScriptOwnerKind.Quest,
                _ => ScriptOwnerKind.Base,
            };
            script.AddScripts(adapter.Scripts, ownKind, aliasId: null);

            switch (adapter)
            {
                case IQuestAdapterGetter quest: script.AddQuest(quest); break;
                case IPerkAdapterGetter perk when perk.ScriptFragments is { } fragments: script.AddPerk(fragments); break;
                case IPackageAdapterGetter package when package.ScriptFragments is { } fragments: script.AddPackage(fragments); break;
                case ISceneAdapterGetter scene when scene.ScriptFragments is { } fragments: script.AddScene(fragments); break;
                case IDialogResponsesAdapterGetter info when info.ScriptFragments is { } fragments: script.AddBeginEnd(fragments, ScriptFragmentKind.InfoBegin, ScriptFragmentKind.InfoEnd); break;
                case IVirtualMachineAdapterIndexedGetter terminal when terminal.ScriptFragments is { } fragments: script.AddTerminal(fragments); break;
            }
            return script;
        }

        private void AddScripts(IEnumerable<IScriptEntryGetter> scripts, string kind, int? aliasId)
        {
            int order = 0;
            foreach (var entry in scripts)
                _attachments.Add(Attachment(entry, kind, aliasId, order++));
        }

        private ScriptAttachmentRow Attachment(IScriptEntryGetter entry, string kind, int? aliasId, int order) =>
            new(_owner, kind, aliasId, order, entry.Name, (int)entry.Flags, ScriptPropertyJson.Serialize(entry.Properties));

        private void AddFragmentScript(IScriptEntryGetter? entry)
        {
            if (entry is null || string.IsNullOrEmpty(entry.Name)) return;
            _attachments.Add(Attachment(entry, ScriptOwnerKind.Fragment, aliasId: null, order: 0));
        }

        private void AddFragment(string kind, int? stage, int? stageIndex, int? fragmentIndex, int? flags, string scriptName, string functionName) =>
            _fragments.Add(new ScriptFragmentRow(_owner, kind, _fragments.Count, stage, stageIndex, fragmentIndex, flags, scriptName, functionName));

        private void AddQuest(IQuestAdapterGetter quest)
        {
            AddFragmentScript(quest.Script);
            foreach (var fragment in quest.Fragments)
                AddFragment(ScriptFragmentKind.QuestStage, fragment.Stage, fragment.StageIndex, null, null, fragment.ScriptName, fragment.FragmentName);
            foreach (var alias in quest.Aliases)
                AddScripts(alias.Scripts, ScriptOwnerKind.Alias, alias.Property.Alias);
        }

        private void AddPerk(IPerkScriptFragmentsGetter fragments)
        {
            AddFragmentScript(fragments.Script);
            foreach (var fragment in fragments.Fragments)
                AddFragment(ScriptFragmentKind.Perk, null, null, fragment.Index, null, fragment.ScriptName, fragment.FragmentName);
        }

        private void AddTerminal(IScriptFragmentsIndexedGetter fragments)
        {
            AddFragmentScript(fragments.Script);
            foreach (var fragment in fragments.Fragments)
                AddFragment(ScriptFragmentKind.Terminal, null, null, fragment.FragmentIndex, null, fragment.ScriptName, fragment.FragmentName);
        }

        private void AddPackage(IPackageScriptFragmentsGetter fragments)
        {
            AddFragmentScript(fragments.Script);
            AddSingle(fragments.OnBegin, ScriptFragmentKind.PackageBegin);
            AddSingle(fragments.OnEnd, ScriptFragmentKind.PackageEnd);
            AddSingle(fragments.OnChange, ScriptFragmentKind.PackageChange);
        }

        private void AddScene(ISceneScriptFragmentsGetter fragments)
        {
            AddBeginEnd(fragments, ScriptFragmentKind.SceneBegin, ScriptFragmentKind.SceneEnd);
            foreach (var phase in fragments.PhaseFragments)
                AddFragment(ScriptFragmentKind.ScenePhase, null, null, phase.Index, (int)phase.Flags, phase.ScriptName, phase.FragmentName);
        }

        private void AddBeginEnd(IScriptFragmentsGetter fragments, string beginKind, string endKind)
        {
            AddFragmentScript(fragments.Script);
            AddSingle(fragments.OnBegin, beginKind);
            AddSingle(fragments.OnEnd, endKind);
        }

        private void AddSingle(IScriptFragmentGetter? fragment, string kind)
        {
            if (fragment is null) return;
            AddFragment(kind, null, null, null, null, fragment.ScriptName, fragment.FragmentName);
        }
    }
}
