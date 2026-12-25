using Newtonsoft.Json;

namespace Skua.Core.Models.Auras;

public enum SubjectType
{
    Self = 0,
    Target = 1,
}

public class Aura
{
    [JsonProperty("val")] public float Value { get; set; } = 1;
    [JsonProperty("icon")] public string Icon { get; set; } = "";
    [JsonProperty("nam")] public string Name { get; set; } = "";
    [JsonProperty("t")] public string Type { get; set; } = "";
    [JsonProperty("cLeaf")] public string cLeaf { get; set; } = "";
    [JsonProperty("dur"), JsonConverter(typeof(DurationConverter))] public int Duration { get; set; }
    [JsonProperty("isNew")] public bool IsNew { get; set; } = true;
    [JsonProperty("ts")] public long UnixTimeStamp { get; set; }
    [JsonProperty("passive")] public bool Passive { get; set; }
    [JsonProperty("potionType")] public string? PotionType { get; set; } = "";
    [JsonProperty("cat")] public string Category { get; set; } = "";
    [JsonProperty("fx")] public string Fx { get; set; } = "";
    [JsonProperty("msgOn")] public string MsgOn { get; set; } = "";
    [JsonProperty("animOn")] public string AnimationOn { get; set; } = "";
    [JsonProperty("animOff")] public string AnimationOff { get; set; } = "";

    private sealed class DurationConverter : JsonConverter<int>
    {
        public override int ReadJson(JsonReader reader, Type type, int current, bool hasCurrent, JsonSerializer serializer)
        {
            if (reader.TokenType != JsonToken.Float)
                return serializer.Deserialize<int>(reader);

            var seconds = Math.Truncate(serializer.Deserialize<double>(reader));
            return seconds is >= int.MinValue and <= int.MaxValue
                ? (int)seconds
                : throw new JsonSerializationException("Aura duration is outside the range of whole seconds.");
        }

        public override void WriteJson(JsonWriter writer, int value, JsonSerializer serializer) => writer.WriteValue(value);
    }

    [JsonIgnore]
    public DateTimeOffset TimeStamp => UnixTimeStamp <= 0
        ? DateTimeOffset.MinValue
        : DateTimeOffset.FromUnixTimeMilliseconds(UnixTimeStamp);

    [JsonIgnore]
    public DateTimeOffset ExpiresAt => TimeStamp.AddSeconds(Duration);

    [JsonIgnore]
    public int RemainingTime => (int)Math.Clamp((ExpiresAt - DateTimeOffset.UtcNow).TotalSeconds, 0, int.MaxValue);

    public string ToJson(Formatting formatting = Formatting.None) => JsonConvert.SerializeObject(this, formatting);

    public override string ToString() => $"{Name} (x{Value})";
}

public class AuraSnapshot
{
    [JsonProperty("nam")] public string Name { get; set; } = "";
    [JsonProperty("n")] public int Stacks { get; set; }
    [JsonProperty("dur")] public double Duration { get; set; }
    [JsonProperty("remaining")] public double RemainingTime { get; set; }
    [JsonProperty("persist")] public bool Persistent { get; set; }
    [JsonProperty("icon")] public string Icon { get; set; } = "";
    [JsonProperty("desc")] public string Description { get; set; } = "";
}
