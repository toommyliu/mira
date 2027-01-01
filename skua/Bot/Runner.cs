using System.Buffers;
using System.Reflection;
using System.Runtime.Loader;
using System.Text.Json.Nodes;
using Mira.Skua.Protocol;
using Newtonsoft.Json.Linq;
using Skua.Core.Interfaces;

namespace Mira.Skua.Bot;

public sealed class Runner : IRunner
{
    internal const long EventFeed = 1;
    private static readonly TimeSpan Cleanup = TimeSpan.FromSeconds(5);

    public byte[] Describe(Start start)
    {
        using var reflection = AssemblyLoadContext.EnterContextualReflection(typeof(Runner).Assembly);
        var options = Options(start);
        options.Initialize(Activator.CreateInstance(Load(start).Type)!);
        return Json.Bytes(options.Describe());
    }

    public Outcome Run(Start start, IConnection connection)
    {
        using var reflection = AssemblyLoadContext.EnterContextualReflection(typeof(Runner).Assembly);
        using var run = CancellationTokenSource.CreateLinkedTokenSource(connection.Stopping);
        var game = new Game(connection, run.Token);
        var dialogs = Dialogs.Current = new Dialogs(game);
        var options = Options(start);
        var status = new Status(start.Script, start.Assembly, run) { Config = options };
        var bot = new MiraBot(game, status, options, dialogs);
        CommunityToolkit.Mvvm.DependencyInjection.Ioc.Default.ConfigureServices(bot.Services);
        Exception? failure = null;
        Faults.Fail = error =>
        {
            if (run.IsCancellationRequested)
                return;
            Interlocked.CompareExchange(ref failure, error, null);
            run.Cancel();
        };
        Faults.Warn = game.Warn;
        Thread? events = null;
        var drops = (Members.Drops)bot.Drops;
        var quests = (Members.Quests)bot.Quests;
        var settings = (Members.Options)bot.Options;
        var boosts = (Members.Boosts)bot.Boosts;
        var handlers = Start(() => bot.HandlerSource.Run(bot, run.Token));
        try
        {
            game.Send(Request.SkuaEvents(EventFeed), game.Stopping);
            drops.Remember();
            quests.Remember();
            events = Start(() => Listen(bot, game));
            var (type, main) = Load(start);
            var script = Activator.CreateInstance(type)!;
            options.Initialize(script);
            var result = main.Invoke(script, BindingFlags.DoNotWrapExceptions, null, [bot], null);
            if (result is Task task)
                task.GetAwaiter().GetResult();
        }
        catch (OperationCanceledException) when (run.IsCancellationRequested)
        {
        }
        catch (Exception error)
        {
            Interlocked.CompareExchange(ref failure, error, null);
        }
        var stopped = run.IsCancellationRequested && failure is null;
        StopSkills(bot, game);
        run.Cancel();
        events?.Join(Cleanup);
        handlers.Join(Cleanup);
        if (failure is not null || (stopped && status.RunStopping))
        {
            var cleanup = new CancellationTokenSource(Cleanup);
            game.Calls = cleanup.Token;
            bot.Stopping(failure, cleanup.Token);
            cleanup.Cancel();
        }
        using (var teardown = new CancellationTokenSource(Cleanup))
        {
            try
            {
                drops.Restore(teardown.Token);
                quests.Restore(teardown.Token);
                settings.Restore(teardown.Token);
                boosts.Restore(teardown.Token);
            }
            catch (Exception error)
            {
                if (error is not OperationCanceledException)
                    game.Warn($"Mira couldn't undo this script's drop, quest, boost and setting changes: {error.Message}");
            }
        }
        bot.Detach();
        Dialogs.Current = null;
        Faults.Fail = null;
        Faults.Warn = null;
        return failure is not null ? Outcome.Failed(failure) : stopped ? Outcome.Stopped : Outcome.Completed;
    }

    public void Fault(Exception error)
    {
        try
        {
            Faults.Report(error);
        }
        catch (AggregateException callbacks)
        {
            Faults.Failed("cancellation", callbacks);
        }
    }

    private static void StopSkills(MiraBot bot, Game game)
    {
        try
        {
            bot.Skills.Stop();
        }
        catch (Exception error)
        {
            if (error is not OperationCanceledException)
                game.Warn($"Mira couldn't stop this script's skills: {error.Message}");
        }
    }

    private static Thread Start(ThreadStart body)
    {
        var thread = new Thread(Faults.Guard(body)) { IsBackground = true };
        thread.Start();
        return thread;
    }

    private static void Listen(MiraBot bot, Game game)
    {
        var flash = (Flash)bot.Flash;
        var read = Request.FeedsNext(EventFeed).Prepare();
        while (!game.Stopping.IsCancellationRequested)
        {
            var next = game.Send(read, game.Stopping);
            if (next?["lagged"]?.GetValue<bool>() == true)
            {
                game.Warn("Mira fell behind on game packets and dropped some, so this script may miss one it's waiting for.");
                game.Counters.Resync();
            }
            foreach (var item in next?["items"]?.AsArray() ?? [])
                Deliver(bot, flash, item!.AsObject());
        }
    }

    private sealed class PacketBuffers : Newtonsoft.Json.IArrayPool<char>
    {
        private readonly ArrayPool<char> pool = ArrayPool<char>.Create(4096, 1);

        public char[] Rent(int minimumLength) => pool.Rent(minimumLength);

        public void Return(char[]? array)
        {
            if (array is not null)
                pool.Return(array, clearArray: true);
        }
    }

    private static readonly PacketBuffers Buffers = new();

    private static JToken ParsePacket(string text)
    {
        using var reader = new Newtonsoft.Json.JsonTextReader(new StringReader(text)) { ArrayPool = Buffers };
        var token = JToken.Load(reader);
        // Like JToken.Parse, reject extra content after the packet.
        while (reader.Read()) { }
        return token;
    }

    internal static void Deliver(MiraBot bot, Flash flash, JsonObject item)
    {
        switch (Json.Text(item["event"]))
        {
            case "counterAttack":
                bot.EventSource.Counters.Deliver((int)item["version"]!, (bool)item["faded"]!);
                break;
            case "extensionResponse":
                var packet = new JObject { ["params"] = ParsePacket(Json.Text(item["packet"]) ?? "null") };
                if (flash.HasCallHandlers)
                    flash.Raise("pext", packet.ToString(Newtonsoft.Json.Formatting.None));
                bot.EventSource.Extension(packet);
                break;
            case "smartFoxDebug":
                var line = Json.Text(item["line"]) ?? string.Empty;
                const string sending = "[Sending - STR]: ";
                if (line.StartsWith(sending + "%xt%zm%", StringComparison.Ordinal))
                {
                    var sent = WithoutLength(line[sending.Length..].Trim());
                    if (flash.HasCallHandlers)
                        flash.Raise("packet", sent);
                    bot.EventSource.Sent(sent);
                }
                else if (flash.HasCallHandlers)
                    flash.Raise("packetFromServer", Received(line));
                break;
        }
    }

    private static string WithoutLength(string text)
    {
        var suffix = text.LastIndexOf(", (len: ", StringComparison.Ordinal);
        if (suffix < 0 || !text.EndsWith(')'))
            return text;
        var digits = text[(suffix + ", (len: ".Length)..^1];
        return digits.Length > 0 && digits.All(char.IsAsciiDigit) ? text[..suffix].TrimEnd() : text;
    }

    private static string Received(string line)
    {
        line = line.Replace("[Sending - STR]: ", "").Replace("[ RECEIVED ]: ", "").Replace("[Sending]: ", "");
        var length = line.IndexOf(", (len: ", StringComparison.Ordinal);
        return length > -1 ? line[..length] : line;
    }

    private static ScriptOptions Options(Start start) => new(JsonNode.Parse(start.Options)!.AsObject());

    private static (Type Type, MethodInfo Main) Load(Start start)
    {
        var context = AssemblyLoadContext.GetLoadContext(typeof(Runner).Assembly)!;
        var assembly = context.LoadFromAssemblyPath(start.Assembly);
        var type = assembly.GetType(start.Class, throwOnError: true)!;
        var main = type.GetMethod("ScriptMain", [typeof(IScriptInterface)])
            ?? throw new MissingMethodException(start.Class, "ScriptMain(IScriptInterface)");
        return (type, main);
    }
}
