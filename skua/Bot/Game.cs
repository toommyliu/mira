using System.IO.MemoryMappedFiles;
using System.Text.Json;
using System.Text.Json.Nodes;
using Mira.Skua.Protocol;

namespace Mira.Skua.Bot;

public sealed class Game
{
    private readonly IConnection connection;
    private readonly AsyncLocal<(CancellationToken? Worker, CallScope? Wait)> calls = new();
    private readonly ThreadLocal<Pace> threads = new(() => new(TimeProvider.System));
    private readonly Pace pooled = new(TimeProvider.System);
    private CancellationToken scriptCalls;
    private int warned;
    private readonly ReplyBuffer replies = new();

    public Game(IConnection connection, CancellationToken stopping)
    {
        this.connection = connection;
        Counters = new CounterAttacks(this);
        Stopping = stopping;
        Calls = stopping;
    }

    internal CounterAttacks Counters { get; }
    public CancellationToken Stopping { get; }

    public CancellationToken Calls
    {
        get
        {
            var (worker, wait) = calls.Value;
            return wait?.Current ?? worker ?? scriptCalls;
        }
        set => scriptCalls = value;
    }

    internal CancellationToken? WorkerCalls
    {
        get => calls.Value.Worker;
        set => calls.Value = (value, null);
    }

    internal void DetachWait()
    {
        if (calls.Value.Wait is not null)
            calls.Value = (WorkerCalls, null);
    }

    internal CallScope? ScopeCalls(CancellationToken token)
    {
        var (worker, wait) = calls.Value;
        var root = worker ?? scriptCalls;
        using var call = BeginCall();
        var parent = call.Token;
        CancellationTokenSource linked;
        if (parent != root)
        {
            // A nested async wait can outlive its parent and still needs to wake on shutdown.
            linked = token.CanBeCanceled && token != parent && token != root
                ? CancellationTokenSource.CreateLinkedTokenSource(root, parent, token)
                : CancellationTokenSource.CreateLinkedTokenSource(root, parent);
        }
        else
        {
            if (!token.CanBeCanceled || token == root)
                return null;
            linked = CancellationTokenSource.CreateLinkedTokenSource(root, token);
        }
        var scope = new CallScope(this, wait, linked);
        calls.Value = (worker, scope);
        return scope;
    }

    internal sealed class CallScope(Game game, CallScope? previous, CancellationTokenSource linked) : IDisposable
    {
        internal CancellationToken Token { get; } = linked.Token;
        private volatile bool active = true;
        private int users = 1;

        internal CancellationToken? Current => active ? Token : null;

        internal CancellationToken? Acquire()
        {
            lock (linked)
            {
                if (!active)
                    return null;
                users++;
                return Token;
            }
        }

        internal void Release()
        {
            lock (linked)
            {
                if (--users == 0)
                    linked.Dispose();
            }
        }

        public void Dispose()
        {
            active = false;
            game.calls.Value = (game.WorkerCalls, previous);
            Release();
        }
    }

    internal readonly ref struct PendingCall(CancellationToken token, CallScope? scope)
    {
        internal CancellationToken Token { get; } = token;
        public void Dispose() => scope?.Release();
    }

    internal PendingCall BeginCall(CancellationToken? cancel = null)
    {
        var (worker, wait) = calls.Value;
        if (cancel is { } supplied && supplied != wait?.Token)
            return new(supplied, null);
        return wait?.Acquire() is { } token ? new(token, wait) : new(worker ?? scriptCalls, null);
    }

    internal JsonNode? TryRead(Request request)
    {
        try
        {
            return Send(request);
        }
        catch (Exception error) when (error is MiraException or OperationCanceledException)
        {
            return null;
        }
    }

    internal T? Send<T>(Request request)
    {
        var reply = Send(request);
        if (typeof(T) == typeof(bool) && reply is JsonValue value && value.TryGetValue<T>(out var flag)
            && Newtonsoft.Json.JsonConvert.DefaultSettings is null)
            return flag;
        return (T?)Json.Convert(reply, typeof(T));
    }

    internal JsonNode? Send(Request request, CancellationToken? cancel = null)
    {
        using var call = BeginCall(cancel);
        call.Token.ThrowIfCancellationRequested();
        byte[] asked = request.Encode();
        if (calls.Value.Worker is not null)
            return Json.ParseReply(connection.Call(asked, call.Token, null));

        var pace = Thread.CurrentThread.IsThreadPoolThread ? pooled : threads.Value!;
        var delay = pace.Delay();
        if (delay > TimeSpan.Zero)
        {
            if (pace.Slowed && Interlocked.Exchange(ref warned, 1) == 0)
                Warn("This script polls the game too fast, so Mira is slowing it down.");
            if (call.Token.WaitHandle.WaitOne(delay))
                throw new OperationCanceledException(call.Token);
        }
        ArraySegment<byte> reply = default;
        try
        {
            reply = connection.Call(asked, call.Token, replies);
            return Json.ParseReply(reply);
        }
        finally
        {
            pace.Answered(asked, reply);
            replies.Return(reply);
        }
    }

    public JsonNode? Ask(JsonObject dialog)
    {
        using var call = BeginCall();
        return Json.Parse(connection.Ask(Json.Bytes(dialog), call.Token));
    }

    internal void Debug(string text) => connection.Log("debug", text);

    public void Log(string text) => connection.Log("info", text);

    public void Warn(string text) => connection.Log("warn", text);
}

public static class Json
{
    public static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);

    public static JsonNode? Node(object? value) => value is null ? null : JsonSerializer.SerializeToNode(value, value.GetType(), Options);

    internal static byte[] Bytes(JsonNode node) => JsonSerializer.SerializeToUtf8Bytes(node, Options);

    internal static JsonNode? Parse(byte[]? json) => json is null ? null : JsonNode.Parse(json);

    // JsonNode.Parse would copy the entire UTF-8 string before we read its text.
    internal static JsonNode? ParseReply(ReadOnlySpan<byte> json) => json switch
    {
        [] => null,
        [(byte)'"', ..] => JsonValue.Create(JsonSerializer.Deserialize<string>(json)),
        _ => JsonNode.Parse(json),
    };

    public static T? DeserializeObject<T>(Stream value)
    {
        using var text = new StreamReader(value);
        if (Newtonsoft.Json.JsonConvert.DefaultSettings is not null)
            return Newtonsoft.Json.JsonConvert.DeserializeObject<T>(text.ReadToEnd());
        return new Newtonsoft.Json.JsonSerializer { CheckAdditionalContent = true }
            .Deserialize<T>(new Newtonsoft.Json.JsonTextReader(text));
    }

    // Scripts load 20 MB files when they start. Several of those on the GC heap at once make the GC
    // grow bookkeeping tables that it never shrinks.
    public static Stream Read(string path)
    {
        using var file = File.OpenRead(path);
        Stream copy = file.CanSeek && file.Length > 0 ? Unmanaged(file.Length) : new MemoryStream();
        try
        {
            file.CopyTo(copy);
        }
        catch
        {
            copy.Dispose();
            throw;
        }
        copy.Position = 0;
        return copy;
    }

    private static MemoryMappedViewStream Unmanaged(long size)
    {
        // On macOS a writable shared mapping needs a temporary file. A private view of a
        // read-only mapping keeps the copy anonymous and charged to the worker.
        using var memory = MemoryMappedFile.CreateNew(null, size, MemoryMappedFileAccess.Read);
        return memory.CreateViewStream(0, size, MemoryMappedFileAccess.CopyOnWrite);
    }

    public static string? Text(JsonNode? node) => node switch
    {
        null => null,
        JsonValue value when value.TryGetValue(out string? text) => text,
        JsonValue value when value.TryGetValue(out bool flag) => flag.ToString(),
        JsonValue value when value.TryGetValue(out double number) => number.ToString(System.Globalization.CultureInfo.InvariantCulture),
        _ => node.ToJsonString(),
    };

    public static object? Convert(JsonNode? node, Type type)
    {
        if (type == typeof(string))
            return Text(node);
        var text = node is JsonValue value && value.TryGetValue(out string? inner) ? inner : node?.ToJsonString();
        if (string.IsNullOrEmpty(text))
            return type.IsValueType ? Activator.CreateInstance(type) : null;
        try
        {
            return Newtonsoft.Json.JsonConvert.DeserializeObject(text, type);
        }
        catch (Newtonsoft.Json.JsonException)
        {
            return System.Convert.ChangeType(text, Nullable.GetUnderlyingType(type) ?? type, System.Globalization.CultureInfo.InvariantCulture);
        }
    }
}
