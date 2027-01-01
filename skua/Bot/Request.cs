using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;

namespace Mira.Skua.Bot;

internal partial class Request
{
    private static readonly JsonSerializerOptions Options = new(Json.Options)
    {
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
    };

    private readonly object payload;

    private Request(object payload) => this.payload = payload;

    internal Request Prepare() => new(Encode());

    internal byte[] Encode() => payload as byte[] ?? JsonSerializer.SerializeToUtf8Bytes(payload, Options);

    // Skua uses 8 to request the player's current walk speed.
    internal static Request Walk(int x, int y, int speed) => PlayerWalkTo(x, y, speed == 8 ? null : speed);

    // A missing key leaves a setting alone. An explicit null clears it.
    internal partial class Patch : Request
    {
        private JsonObject Fields { get; }

        private Patch(JsonObject fields) : base(fields) => Fields = fields;

        private Patch(string domain, string op) : this(new JsonObject { ["domain"] = domain, ["op"] = op }) { }

        internal Patch Before(JsonNode? config, Patch? previous = null)
        {
            var restore = previous ?? new Patch(new JsonObject());
            foreach (var (key, value) in Fields)
                restore.Fields[key] = (key is "domain" or "op" ? value : config?[key])?.DeepClone();
            return restore;
        }
    }
}
