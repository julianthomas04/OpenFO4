using System.Text.Json;
using AssetConverter.Abc;

namespace AssetConverter.UiLayout
{
    /// <summary>
    /// The <c>callSites</c> section of a layout document: <c>"Class.method": [call, ...]</c>, the calls in bytecode order.
    /// <list type="bullet">
    /// <item>call: <c>{"offset", "callee", "args": [argument, ...], "guards": [guard, ...]}</c>; <c>guards</c> is left out when empty.</item>
    /// <item>operand: <c>{"kind": "literal", "value": constant}</c>, or <c>{"kind": k, "source": expression}</c> for any other value, where
    /// <c>k</c> is <c>constant</c>, <c>parameter</c> (<c>$1</c> is the first), <c>local</c>, <c>this</c>, <c>property</c>, <c>callResult</c>,
    /// <c>computed</c> or <c>unknown</c>; <c>source</c> shows <c>?</c> where the walker could not describe a part.</item>
    /// <item>argument: an operand, plus <c>choices: [choice, ...]</c> when it may be one of several values on the paths that met (a conditional expression, a register assigned on one path). A choice is an operand
    /// (<c>kind</c> and <c>value</c> for a constant, <c>kind</c> and <c>source</c> for a non-constant arm, <c>unknown</c> kind when the paths are too many to list) and <c>guards</c>, left out when empty.</item>
    /// <item>guard: <c>{"op": o, "left": operand, "right": operand, "whenTrue": bool}</c>, guards outermost first, meaning the code runs only when
    /// <c>left o right</c> is <c>whenTrue</c>; <c>o</c> is <c>==</c>, <c>===</c>, <c>&lt;</c>, <c>&lt;=</c>, <c>&gt;</c> or <c>&gt;=</c>, or <c>truthy</c> with
    /// no <c>right</c> for a branch on the truth of <c>left</c>. A guard that cannot be derived is <c>{"unknown": reason}</c> (in a method with exception handlers every guard is the single unknown "method has exception handlers"); one the code
    /// satisfies by any of several routes is <c>{"anyOf": [[guard, ...], ...]}</c>. A call with no <c>guards</c> runs on every path that returns.</item>
    /// </list>
    /// </summary>
    internal static class UiCallSiteJson
    {
        public static void Write(Utf8JsonWriter json, IReadOnlyDictionary<string, IReadOnlyList<AbcCallSite>> callSites)
        {
            json.WriteStartObject("callSites");
            foreach ((string method, IReadOnlyList<AbcCallSite> sites) in callSites)
            {
                json.WriteStartArray(method);
                foreach (AbcCallSite site in sites)
                    Call(json, site);
                json.WriteEndArray();
            }
            json.WriteEndObject();
        }

        private static void Call(Utf8JsonWriter json, AbcCallSite site)
        {
            json.WriteStartObject();
            json.WriteNumber("offset", site.Offset);
            json.WriteString("callee", site.Callee);
            json.WriteStartArray("args");
            foreach (AbcSiteArgument argument in site.Arguments)
            {
                json.WriteStartObject();
                OperandProperties(json, argument.Value);
                if (argument.Choices.Count > 0)
                {
                    json.WriteStartArray("choices");
                    foreach (AbcChoice choice in argument.Choices)
                    {
                        json.WriteStartObject();
                        OperandProperties(json, choice.Value);
                        Guards(json, choice.Guards);
                        json.WriteEndObject();
                    }
                    json.WriteEndArray();
                }
                json.WriteEndObject();
            }
            json.WriteEndArray();
            Guards(json, site.Guards);
            json.WriteEndObject();
        }

        private static void Guards(Utf8JsonWriter json, IReadOnlyList<AbcGuard> guards)
        {
            if (guards.Count == 0)
                return;
            json.WritePropertyName("guards");
            GuardArray(json, guards);
        }

        private static void GuardArray(Utf8JsonWriter json, IReadOnlyList<AbcGuard> guards)
        {
            json.WriteStartArray();
            foreach (AbcGuard guard in guards)
                Guard(json, guard);
            json.WriteEndArray();
        }

        private static void Guard(Utf8JsonWriter json, AbcGuard guard)
        {
            json.WriteStartObject();
            if (guard.UnknownReason is { } reason)
                json.WriteString("unknown", reason);
            else if (guard.AnyOf is { } alternatives)
            {
                json.WriteStartArray("anyOf");
                foreach (IReadOnlyList<AbcGuard> alternative in alternatives)
                    GuardArray(json, alternative);
                json.WriteEndArray();
            }
            else
            {
                AbcCondition condition = guard.Condition!;
                json.WriteString("op", condition.Operator);
                Operand(json, "left", condition.Left);
                if (condition.Right is { } right)
                    Operand(json, "right", right);
                json.WriteBoolean("whenTrue", guard.WhenTrue);
            }
            json.WriteEndObject();
        }

        private static void Operand(Utf8JsonWriter json, string name, AbcSiteValue operand)
        {
            json.WriteStartObject(name);
            OperandProperties(json, operand);
            json.WriteEndObject();
        }

        private static void OperandProperties(Utf8JsonWriter json, AbcSiteValue operand)
        {
            json.WriteString("kind", JsonNamingPolicy.CamelCase.ConvertName(operand.Kind.ToString()));
            if (operand.Literal is { } literal)
            {
                json.WritePropertyName("value");
                UiLayoutJson.Value(json, literal);
            }
            else
                json.WriteString("source", operand.Source);
        }
    }
}
