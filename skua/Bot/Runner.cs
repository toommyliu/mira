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
    internal static readonly TimeSpan Cleanup = TimeSpan.FromSeconds(5);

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
        using var run = new CancellationTokenSource();
        var game = new Game(connection, run.Token);
        var dialogs = Dialogs.Current = new Dialogs(game);
        var options = Options(start);
        var status = new Status(start.Script, start.Assembly, run) { Config = options };
        using var stopping = connection.Stopping.UnsafeRegister(_ => status.Cancel(), null);
        var bot = new MiraBot(game, status, options, dialogs);
        CommunityToolkit.Mvvm.DependencyInjection.Ioc.Default.ConfigureServices(bot.Services);
        Exception? failure = null;
        Faults.Fail = error =>
        {
            if (run.IsCancellationRequested)
                return;
            Interlocked.CompareExchange(ref failure, error, null);
            _ = status.Cancel();
        };
        Faults.Warn = game.Warn;
        Thread? events = null;
        var drops = (Members.Drops)bot.Drops;
        var quests = (Members.Quests)bot.Quests;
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
        var cancellation = status.Cancel();
        if (Task.WaitAny([cancellation], Cleanup) < 0 || events?.Join(Cleanup) == false || !handlers.Join(Cleanup))
            connection.Retire();
        if (failure is not null || (stopped && status.RunStopping))
        {
            var cleanup = new CancellationTokenSource();
            game.Calls = cleanup.Token;
            var callback = Start(() => bot.Stopping(failure, cleanup.Token));
            var finished = callback.Join(Cleanup);
            var cancel = cleanup.CancelAsync();
            if ((!finished && !callback.Join(500)) || Task.WaitAny([cancel], Cleanup) < 0)
                connection.Retire();
        }
        bot.Detach();
        Dialogs.Current = null;
        Faults.Fail = null;
        Faults.Warn = null;
        return failure is not null ? Outcome.Failed(failure) : stopped ? Outcome.Stopped : Outcome.Completed;
    }

    public void Fault(Exception error) => Faults.Report(error);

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
        while (!game.Stopping.IsCancellationRequested)
        {
            var next = game.Send(Request.FeedsNext(EventFeed), game.Stopping);
            if (next?["lagged"]?.GetValue<bool>() == true)
            {
                game.Warn("Mira fell behind on game packets and dropped some, so this script may miss one it's waiting for.");
                game.Counters.Resync();
            }
            foreach (var item in next?["items"]?.AsArray() ?? [])
                Deliver(bot, flash, item!.AsObject());
        }
    }

    internal static void Deliver(MiraBot bot, Flash flash, JsonObject item)
    {
        switch (Json.Text(item["event"]))
        {
            case "counterAttack":
                bot.EventSource.Counters.Deliver((int)item["version"]!, (bool)item["faded"]!);
                break;
            case "extensionResponse":
                var packet = new JObject { ["params"] = JToken.Parse(Json.Text(item["packet"]) ?? "null") };
                flash.Raise("pext", packet.ToString(Newtonsoft.Json.Formatting.None));
                bot.EventSource.Extension(packet);
                break;
            case "smartFoxDebug":
                var line = Json.Text(item["line"]) ?? string.Empty;
                const string sending = "[Sending - STR]: ";
                var sent = line.StartsWith(sending, StringComparison.Ordinal)
                    ? WithoutLength(line[sending.Length..].Trim())
                    : line;
                if (sent.StartsWith("%xt%zm%", StringComparison.Ordinal))
                {
                    flash.Raise("packet", sent);
                    bot.EventSource.Sent(sent);
                }
                else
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
