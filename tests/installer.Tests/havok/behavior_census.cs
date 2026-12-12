using System.Globalization;
using System.Text;
using AssetConverter.Havok.Behavior;

namespace InstallerTests.Havok
{
    /// <summary>
    /// Renders a markdown census of converted behavior graphs: what the engine's game-to-graph name mapping needs to know about each
    /// graph (events, variables, state machines with their transitions, the raw animation names of the clip generators) and what the
    /// converter still keeps opaque.
    /// </summary>
    internal static class BehaviorCensus
    {
        private const string NoEvent = "(none)";

        public static string Render(IEnumerable<(string Graph, BehaviorFileDocument Document)> graphs)
        {
            var text = new StringBuilder("# Behavior graph census\n");
            foreach (var (graph, document) in graphs.OrderBy(g => g.Graph, StringComparer.Ordinal))
                RenderGraph(text, graph, document);
            return text.ToString();
        }

        private static void RenderGraph(StringBuilder text, string graph, BehaviorFileDocument document)
        {
            text.Append("\n## ").Append(graph).Append('\n');
            RenderClassHistogram(text, document);
            RenderEvents(text, document);
            RenderVariables(text, document);
            RenderStateMachines(text, document);
            RenderClips(text, document);
            RenderOpaque(text, document);
        }

        private static void RenderClassHistogram(StringBuilder text, BehaviorFileDocument document)
        {
            text.Append("\n### Classes\n\n");
            foreach (var group in document.Nodes.GroupBy(n => n.ClassName, StringComparer.Ordinal).OrderBy(g => g.Key, StringComparer.Ordinal))
                text.Append("- ").Append(group.Key).Append(": ").Append(group.Count()).Append('\n');
        }

        private static void RenderEvents(StringBuilder text, BehaviorFileDocument document)
        {
            text.Append("\n### Events\n\n");
            for (int i = 0; i < document.Events.Count; i++)
                text.Append(i).Append(": ").Append(document.Events[i]).Append('\n');
        }

        private static void RenderVariables(StringBuilder text, BehaviorFileDocument document)
        {
            text.Append("\n### Variables\n\n| name | type | initial |\n|---|---|---|\n");
            foreach (var variable in document.Variables)
                text.Append("| ").Append(variable.Name).Append(" | ").Append(variable.Type).Append(" | ").Append(Initial(variable.Initial)).Append(" |\n");
        }

        private static string Initial(object? value) => value switch
        {
            null => "null",
            IEnumerable<float> vector => "[" + string.Join(", ", vector.Select(v => v.ToString(CultureInfo.InvariantCulture))) + "]",
            IFormattable number => number.ToString(null, CultureInfo.InvariantCulture),
            _ => value.ToString() ?? "null",
        };

        private static void RenderStateMachines(StringBuilder text, BehaviorFileDocument document)
        {
            text.Append("\n### State machines\n");
            foreach (var node in document.Nodes.Where(n => n.Fields is StateMachineFields))
            {
                var machine = (StateMachineFields)node.Fields!;
                text.Append("\n#### ").Append(node.Name ?? "(unnamed)").Append(" (node ").Append(node.Id).Append(")\n\n");
                var states = machine.States.Select(id => document.Nodes[id]).ToList();
                var stateNames = states.ToDictionary(s => ((StateMachineStateInfoFields)s.Fields!).StateId, s => s.Name ?? "(unnamed)");
                foreach (var state in states)
                {
                    var info = (StateMachineStateInfoFields)state.Fields!;
                    text.Append("- state ").Append(info.StateId).Append(' ').Append(state.Name ?? "(unnamed)").Append('\n');
                    foreach (var transition in info.Transitions)
                        RenderTransition(text, document, stateNames, transition, "  - ");
                }
                foreach (var transition in machine.WildcardTransitions)
                    RenderTransition(text, document, stateNames, transition, "- wildcard ");
            }
        }

        private static void RenderTransition(
            StringBuilder text, BehaviorFileDocument document, IReadOnlyDictionary<int, string> stateNames, BehaviorTransition transition, string prefix)
        {
            string target = stateNames.GetValueOrDefault(transition.ToStateId, "?");
            text.Append(prefix).Append(EventName(document, transition.EventId)).Append(" -> ").Append(transition.ToStateId).Append(' ').Append(target).Append('\n');
        }

        private static string EventName(BehaviorFileDocument document, int id) =>
            id >= 0 && id < document.Events.Count ? document.Events[id] : NoEvent;

        private static void RenderClips(StringBuilder text, BehaviorFileDocument document)
        {
            text.Append("\n### Clip generators\n\n");
            foreach (var node in document.Nodes.Where(n => n.Fields is ClipGeneratorFields))
            {
                var clip = (ClipGeneratorFields)node.Fields!;
                text.Append("- ").Append(node.Name ?? "(unnamed)").Append(": ").Append(clip.AnimationName ?? "(no animation)").Append(" [").Append(clip.Mode).Append(']');
                if (clip.Triggers.Count > 0)
                    text.Append(" triggers: ").Append(string.Join(", ", clip.Triggers.Select(t =>
                        $"{EventName(document, t.Event?.Id ?? -1)}@{t.LocalTime.ToString(CultureInfo.InvariantCulture)}")));
                text.Append('\n');
            }
        }

        private static void RenderOpaque(StringBuilder text, BehaviorFileDocument document)
        {
            text.Append("\n### Opaque classes\n\n");
            var opaque = document.Nodes.Where(n => n.Fields is null).GroupBy(n => n.ClassName, StringComparer.Ordinal).OrderBy(g => g.Key, StringComparer.Ordinal).ToList();
            if (opaque.Count == 0) text.Append("none\n");
            foreach (var group in opaque)
                text.Append("- ").Append(group.Key).Append(": ").Append(group.Count()).Append('\n');
        }
    }
}
