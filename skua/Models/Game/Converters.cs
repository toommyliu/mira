using Newtonsoft.Json;
using Skua.Core.Models.Items;

namespace Skua.Core.Models.Converters;

public class StringBoolConverter : JsonConverter
{
    public override bool CanConvert(Type objectType) => objectType == typeof(bool);

    public override object ReadJson(JsonReader reader, Type objectType, object existingValue, JsonSerializer serializer)
    {
        var value = reader.Value;
        if (value is bool)
            return value;
        var text = value?.ToString();
        return text == "1" || string.Equals(text, bool.TrueString, StringComparison.OrdinalIgnoreCase);
    }

    public override void WriteJson(JsonWriter writer, object value, JsonSerializer serializer) =>
        writer.WriteValue((bool)value ? "1" : "0");
}

public class IntConverter : JsonConverter<int>
{
    public override int ReadJson(JsonReader reader, Type objectType, int existingValue, bool hasExistingValue, JsonSerializer serializer) =>
        int.TryParse(reader.Value?.ToString(), out var number) ? number : 1;

    public override void WriteJson(JsonWriter writer, int value, JsonSerializer serializer) => writer.WriteValue(value);
}

public class TrimConverter : JsonConverter
{
    public override bool CanConvert(Type objectType) => objectType == typeof(string);

    public override object ReadJson(JsonReader reader, Type objectType, object existingValue, JsonSerializer serializer) =>
        ((string?)reader.Value)?.Trim();

    public override void WriteJson(JsonWriter writer, object value, JsonSerializer serializer) => serializer.Serialize(writer, value);
}

public class DictionaryListConverter<TKey, TVal> : JsonConverter
{
    public override bool CanConvert(Type objectType) => objectType == typeof(List<TVal>);

    public override object ReadJson(JsonReader reader, Type objectType, object existingValue, JsonSerializer serializer) =>
        new List<TVal>(serializer.Deserialize<Dictionary<TKey, TVal>>(reader).Values);

    public override void WriteJson(JsonWriter writer, object value, JsonSerializer serializer) => serializer.Serialize(writer, value);
}

public class QuestRewardConverter : JsonConverter
{
    public override bool CanConvert(Type objectType) => objectType == typeof(List<ItemBase>);

    public override object ReadJson(JsonReader reader, Type objectType, object existingValue, JsonSerializer serializer)
    {
        var groups = serializer.Deserialize<Dictionary<string, Dictionary<int, ItemBase>>>(reader);
        var rewards = new List<ItemBase>();
        foreach (var group in groups.Values)
            rewards.AddRange(group.Values);
        return rewards;
    }

    public override void WriteJson(JsonWriter writer, object value, JsonSerializer serializer) => serializer.Serialize(writer, value);
}
