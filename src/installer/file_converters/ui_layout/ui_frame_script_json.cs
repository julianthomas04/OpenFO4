using System.Text.Json;

namespace AssetConverter.UiLayout
{
    /// <summary>
    /// The <c>frameScripts</c> section of a layout document: <c>"Class": {"1": "frame1", ...}</c>, the method each one-based frame of the
    /// class's timeline runs.
    /// </summary>
    internal static class UiFrameScriptJson
    {
        public static void Write(Utf8JsonWriter json, IReadOnlyDictionary<string, IReadOnlyDictionary<int, string>> frameScripts)
        {
            json.WriteStartObject("frameScripts");
            foreach ((string className, IReadOnlyDictionary<int, string> frames) in frameScripts)
            {
                json.WriteStartObject(className);
                foreach ((int frame, string method) in frames.OrderBy(f => f.Key))
                    json.WriteString(UiLayoutJson.Invariant(frame), method);
                json.WriteEndObject();
            }
            json.WriteEndObject();
        }
    }
}
