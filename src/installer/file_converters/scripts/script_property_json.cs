using System.Globalization;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter.Scripts
{
    /// <summary>
    /// The JSON of a script's properties as <c>script_attachments.properties</c> stores it: an array of
    /// <c>{"name", "flags", "type", "value"}</c> objects in record order. The shape of each type's value is documented in
    /// <c>esm_schema.sql</c> next to the table and in docs/installer/scripts.md.
    /// </summary>
    internal static class ScriptPropertyJson
    {
        private static readonly JsonWriterOptions Options = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

        public static string Serialize(IEnumerable<IScriptPropertyGetter> properties)
        {
            using var buffer = new MemoryStream();
            using (var writer = new Utf8JsonWriter(buffer, Options))
                WriteProperties(writer, properties);
            return Encoding.UTF8.GetString(buffer.ToArray());
        }

        private static void WriteProperties(Utf8JsonWriter writer, IEnumerable<IScriptPropertyGetter> properties)
        {
            writer.WriteStartArray();
            foreach (var property in properties)
                WriteProperty(writer, property);
            writer.WriteEndArray();
        }

        private static void WriteProperty(Utf8JsonWriter writer, IScriptPropertyGetter property)
        {
            writer.WriteStartObject();
            writer.WriteString("name", property.Name);
            writer.WriteNumber("flags", (int)property.Flags);
            writer.WriteString("type", TypeName(property));
            writer.WritePropertyName("value");
            WriteValue(writer, property);
            writer.WriteEndObject();
        }

        private static string TypeName(IScriptPropertyGetter property) => property switch
        {
            IScriptObjectPropertyGetter => "object",
            IScriptStringPropertyGetter => "string",
            IScriptIntPropertyGetter => "int",
            IScriptFloatPropertyGetter => "float",
            IScriptBoolPropertyGetter => "bool",
            IScriptVariablePropertyGetter => "variable",
            IScriptStructPropertyGetter => "struct",
            IScriptObjectListPropertyGetter => "object_array",
            IScriptStringListPropertyGetter => "string_array",
            IScriptIntListPropertyGetter => "int_array",
            IScriptFloatListPropertyGetter => "float_array",
            IScriptBoolListPropertyGetter => "bool_array",
            IScriptVariableListPropertyGetter => "variable_array",
            IScriptStructListPropertyGetter => "struct_array",
            _ => "none",
        };

        private static void WriteValue(Utf8JsonWriter writer, IScriptPropertyGetter property)
        {
            switch (property)
            {
                case IScriptObjectPropertyGetter value: WriteObject(writer, value); break;
                case IScriptStringPropertyGetter value: writer.WriteStringValue(value.Data); break;
                case IScriptIntPropertyGetter value: writer.WriteNumberValue(value.Data); break;
                case IScriptFloatPropertyGetter value: WriteFloat(writer, value.Data); break;
                case IScriptBoolPropertyGetter value: writer.WriteBooleanValue(value.Data); break;
                case IScriptVariablePropertyGetter value: writer.WriteNumberValue(value.Data); break;
                case IScriptStructPropertyGetter value: WriteStruct(writer, value.Members.SelectMany(member => member.Properties)); break;
                case IScriptObjectListPropertyGetter value: WriteArray(writer, value.Objects, WriteObject); break;
                case IScriptStringListPropertyGetter value: WriteArray(writer, value.Data, (w, item) => w.WriteStringValue(item)); break;
                case IScriptIntListPropertyGetter value: WriteArray(writer, value.Data, (w, item) => w.WriteNumberValue(item)); break;
                case IScriptFloatListPropertyGetter value: WriteArray(writer, value.Data, WriteFloat); break;
                case IScriptBoolListPropertyGetter value: WriteArray(writer, value.Data, (w, item) => w.WriteBooleanValue(item)); break;
                case IScriptVariableListPropertyGetter value: WriteArray(writer, value.Data, (w, item) => w.WriteNumberValue(item)); break;
                case IScriptStructListPropertyGetter value: WriteArray(writer, value.Structs, (w, item) => WriteStruct(w, item.Members)); break;
                default: writer.WriteNullValue(); break;
            }
        }

        // Mutagen reads one struct value as a single entry whose properties are the members; the members of every entry are its members in order.
        private static void WriteStruct(Utf8JsonWriter writer, IEnumerable<IScriptPropertyGetter> members) => WriteProperties(writer, members);

        // A "None" object has no form key; the alias is the quest alias the object stands for, -1 for none.
        private static void WriteObject(Utf8JsonWriter writer, IScriptObjectPropertyGetter value)
        {
            writer.WriteStartObject();
            if (value.Object.IsNull)
                writer.WriteNull("form_key");
            else
                writer.WriteString("form_key", value.Object.FormKey.ToString());
            writer.WriteNumber("alias", value.Alias);
            writer.WriteEndObject();
        }

        // The shortest text that reads back as the same 32-bit float; JSON has no NaN or infinity, so those three are written as strings.
        private static void WriteFloat(Utf8JsonWriter writer, float value)
        {
            if (float.IsFinite(value))
                writer.WriteRawValue(value.ToString("R", CultureInfo.InvariantCulture), skipInputValidation: true);
            else
                writer.WriteStringValue(value.ToString(CultureInfo.InvariantCulture));
        }

        private static void WriteArray<T>(Utf8JsonWriter writer, IEnumerable<T> items, Action<Utf8JsonWriter, T> writeItem)
        {
            writer.WriteStartArray();
            foreach (var item in items)
                writeItem(writer, item);
            writer.WriteEndArray();
        }
    }
}
