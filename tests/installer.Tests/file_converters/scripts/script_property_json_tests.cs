using System.Globalization;
using System.Text.Json;
using AssetConverter.Scripts;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Xunit;

namespace InstallerTests.FileConverters.Scripts
{
    // The property JSON of script_attachments, built from Mutagen's in-memory property objects; the shape is the documented contract.
    public sealed class ScriptPropertyJsonTests
    {
        private static readonly FormKey Target = FormKey.Factory("075039:Fallout4.esm");

        private static JsonElement Single(ScriptProperty property) =>
            JsonDocument.Parse(ScriptPropertyJson.Serialize([property])).RootElement.EnumerateArray().Single();

        private static string Raw(ScriptProperty property) => Single(property).GetProperty("value").GetRawText();

        [Fact]
        public void Serialize_WritesNameFlagsTypeAndValueOfEachPropertyInOrder()
        {
            var json = JsonDocument.Parse(ScriptPropertyJson.Serialize(
            [
                new ScriptIntProperty { Name = "Count", Flags = ScriptProperty.Flag.Edited, Data = -5 },
                new ScriptBoolProperty { Name = "Enabled", Flags = ScriptProperty.Flag.Removed, Data = true },
            ])).RootElement;

            Assert.Equal(2, json.GetArrayLength());
            Assert.Equal("""{"name":"Count","flags":1,"type":"int","value":-5}""", json[0].GetRawText());
            Assert.Equal("""{"name":"Enabled","flags":3,"type":"bool","value":true}""", json[1].GetRawText());
        }

        [Fact]
        public void Serialize_NoPropertiesIsAnEmptyArray()
        {
            Assert.Equal("[]", ScriptPropertyJson.Serialize([]));
        }

        [Fact]
        public void Serialize_AnObjectCarriesItsFormKeyAndAlias()
        {
            var property = new ScriptObjectProperty { Name = "PipBoy", Alias = 4 };
            property.Object.FormKey = Target;

            Assert.Equal("object", Single(property).GetProperty("type").GetString());
            Assert.Equal("""{"form_key":"075039:Fallout4.esm","alias":4}""", Raw(property));
        }

        [Fact]
        public void Serialize_ANoneObjectHasANullFormKeyAndNoAlias()
        {
            Assert.Equal("""{"form_key":null,"alias":-1}""", Raw(new ScriptObjectProperty { Name = "Nothing", Alias = -1 }));
        }

        [Fact]
        public void Serialize_AStringIsKeptExactly()
        {
            const string text = "  Mixed Case \"quoted\" <tag> & Ümlaut\ttab  ";

            Assert.Equal(text, Single(new ScriptStringProperty { Name = "Anim", Data = text }).GetProperty("value").GetString());
        }

        [Theory]
        [InlineData(0.1f)]
        [InlineData(-3812.25f)]
        [InlineData(1.17549435E-38f)]
        [InlineData(3.40282347E+38f)]
        [InlineData(16777217f)]
        public void Serialize_AFloatReadsBackAsTheSame32BitValue(float value)
        {
            string raw = Raw(new ScriptFloatProperty { Name = "F", Data = value });

            Assert.Equal(BitConverter.SingleToInt32Bits(value), BitConverter.SingleToInt32Bits(float.Parse(raw, CultureInfo.InvariantCulture)));
        }

        [Fact]
        public void Serialize_AFloatIsWrittenInTheShortestRoundTripForm()
        {
            Assert.Equal("0.1", Raw(new ScriptFloatProperty { Name = "F", Data = 0.1f }));
        }

        [Theory]
        [InlineData(float.NaN, "\"NaN\"")]
        [InlineData(float.PositiveInfinity, "\"Infinity\"")]
        [InlineData(float.NegativeInfinity, "\"-Infinity\"")]
        public void Serialize_ANonFiniteFloatIsAString(float value, string expected)
        {
            Assert.Equal(expected, Raw(new ScriptFloatProperty { Name = "F", Data = value }));
        }

        [Fact]
        public void Serialize_AVariableIsItsRawInteger()
        {
            var element = Single(new ScriptVariableProperty { Name = "V", Data = 0x12345678 });

            Assert.Equal("variable", element.GetProperty("type").GetString());
            Assert.Equal(0x12345678, element.GetProperty("value").GetInt32());
        }

        [Fact]
        public void Serialize_APropertyWithoutAValueTypeIsNone()
        {
            var element = Single(new ScriptProperty { Name = "Unset" });

            Assert.Equal("none", element.GetProperty("type").GetString());
            Assert.Equal(JsonValueKind.Null, element.GetProperty("value").ValueKind);
        }

        [Fact]
        public void Serialize_AStructIsTheArrayOfItsTypedMembers()
        {
            var property = new ScriptStructProperty
            {
                Name = "Settings",
                Members = { new ScriptEntry { Properties = { new ScriptIntProperty { Name = "Level", Data = 3 }, new ScriptStringProperty { Name = "Tag", Data = "a" } } } },
            };

            Assert.Equal("struct", Single(property).GetProperty("type").GetString());
            Assert.Equal("""[{"name":"Level","flags":1,"type":"int","value":3},{"name":"Tag","flags":1,"type":"string","value":"a"}]""", Raw(property));
        }

        [Fact]
        public void Serialize_AStructArrayIsAnArrayOfMemberArrays()
        {
            var property = new ScriptStructListProperty
            {
                Name = "Entries",
                Structs =
                {
                    new ScriptEntryStructs { Members = { new ScriptFloatProperty { Name = "Weight", Data = 0.5f } } },
                    new ScriptEntryStructs { Members = { new ScriptBoolProperty { Name = "On", Data = false } } },
                },
            };

            Assert.Equal("struct_array", Single(property).GetProperty("type").GetString());
            Assert.Equal("""[[{"name":"Weight","flags":1,"type":"float","value":0.5}],[{"name":"On","flags":1,"type":"bool","value":false}]]""", Raw(property));
        }

        [Fact]
        public void Serialize_ArraysOfScalarsHoldTheirElementValuesInOrder()
        {
            var objects = new ScriptObjectListProperty { Name = "Refs", Objects = { new ScriptObjectProperty { Alias = -1 }, new ScriptObjectProperty { Alias = 2 } } };
            objects.Objects[0].Object.FormKey = Target;
            (ScriptProperty Property, string Type, string Value)[] cases =
            [
                (objects, "object_array", """[{"form_key":"075039:Fallout4.esm","alias":-1},{"form_key":null,"alias":2}]"""),
                (new ScriptStringListProperty { Name = "S", Data = { "b", "A" } }, "string_array", """["b","A"]"""),
                (new ScriptIntListProperty { Name = "I", Data = { 3, -1 } }, "int_array", "[3,-1]"),
                (new ScriptFloatListProperty { Name = "F", Data = { 1.5f, 0.1f } }, "float_array", "[1.5,0.1]"),
                (new ScriptBoolListProperty { Name = "B", Data = { true, false } }, "bool_array", "[true,false]"),
                (new ScriptVariableListProperty { Name = "V", Data = { 7 } }, "variable_array", "[7]"),
                (new ScriptIntListProperty { Name = "Empty" }, "int_array", "[]"),
            ];

            foreach (var (property, type, value) in cases)
            {
                Assert.Equal(type, Single(property).GetProperty("type").GetString());
                Assert.Equal(value, Raw(property));
            }
        }
    }
}
