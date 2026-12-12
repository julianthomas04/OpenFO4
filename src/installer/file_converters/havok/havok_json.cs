using System.Text.Json;

namespace AssetConverter.Havok
{
    /// <summary>The JSON text the Havok converters write: indented, camelCase, and "\n" line ends on every platform so output is byte-identical wherever it is converted.</summary>
    internal static class HavokJson
    {
        private static readonly JsonSerializerOptions Options = new() { WriteIndented = true, PropertyNamingPolicy = JsonNamingPolicy.CamelCase };

        /// <summary>Serializes by runtime type, so derived records keep their members.</summary>
        public static string Serialize(object value)
        {
            ArgumentNullException.ThrowIfNull(value);
            return JsonSerializer.Serialize(value, value.GetType(), Options).ReplaceLineEndings("\n");
        }
    }
}
