using System.Collections.Concurrent;
using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Mira.Skua.Protocol;

namespace Mira.Skua.Tests;

sealed class Offline(Func<string, JsonObject, CancellationToken, JsonNode?> answer) : IConnection
{
    public Offline(Func<string, JsonObject, JsonNode?> answer)
        : this((key, request, _) => answer(key, request))
    {
    }

    public Offline(Dictionary<string, JsonNode?>? answers = null)
        : this((key, _) => answers?.GetValueOrDefault(key)?.DeepClone())
    {
    }

    public ConcurrentQueue<JsonObject> Calls { get; } = new();

    public ConcurrentQueue<JsonObject> Asks { get; } = new();

    public Func<JsonObject, JsonNode?> Answer { get; init; } = _ => null;

    public Action<string, CancellationToken>? BeforeReply { get; set; }

    public CancellationToken Stopping => CancellationToken.None;
    public bool Retired { get; private set; }
    public void Retire() => Retired = true;

    public byte[]? Call(byte[] json, CancellationToken cancel)
    {
        cancel.ThrowIfCancellationRequested();
        var request = JsonNode.Parse(json)!.AsObject();
        Calls.Enqueue(request);
        var key = request["function"] is { } function
            ? $"{function}:{request["args"]?.AsArray().FirstOrDefault()}"
            : $"{request["domain"]}.{request["op"]}";
        var reply = answer(key, request, cancel);
        if (key == "feeds.next" && reply is null)
            cancel.WaitHandle.WaitOne();
        BeforeReply?.Invoke(key, cancel);
        return Encode(reply);
    }

    public byte[]? Ask(byte[] json, CancellationToken cancel)
    {
        var dialog = JsonNode.Parse(json)!.AsObject();
        Asks.Enqueue(dialog);
        return Encode(Answer(dialog));
    }

    public ConcurrentQueue<(string Level, string Text)> Logs { get; } = new();

    public void Log(string level, string text) => Logs.Enqueue((level, text));

    public MiraBot Bot()
    {
        var run = new CancellationTokenSource();
        var game = new Game(this, run.Token);
        return new MiraBot(game, new Status("Test.cs", "Test.dll", run), new ScriptOptions([]), new Dialogs(game));
    }

    private static byte[] Encode(JsonNode? answer) => System.Text.Json.JsonSerializer.SerializeToUtf8Bytes(answer);

    public static MiraBot Bot(Dictionary<string, JsonNode?>? answers = null) => new Offline(answers).Bot();
}
