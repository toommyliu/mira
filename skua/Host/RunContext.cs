using System.Diagnostics;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Runtime.Loader;
using Mira.Skua.Protocol;

namespace Mira.Skua;

sealed class RunContext(string name, string? core) : AssemblyLoadContext(name, isCollectible: true)
{
    public static readonly string[] Private =
        ["Mira.Skua.Bot", "Skua.Core", "Skua.Core.Interfaces", "Skua.Core.Models", "Skua.Core.Utils", "Newtonsoft.Json", "CommunityToolkit.Mvvm"];

    public const string Core = "SkuaCore";

    private IRunner? runner;

    public static void ContainFaults() => ExceptionHandling.SetUnhandledExceptionHandler(Contain);

    protected override Assembly? Load(AssemblyName assembly)
    {
        if (assembly.Name == Core && core is not null)
            return LoadFromAssemblyPath(core);
        // The serializer caches reflected types. Load it beside the scripts so both unload together.
        if (assembly.Name == "System.Text.Json")
            return LoadFromAssemblyPath(typeof(System.Text.Json.JsonSerializer).Assembly.Location);
        // HTTP JSON helpers expose the serializer's types in their public signatures.
        if (assembly.Name == "System.Net.Http.Json")
            return LoadFromAssemblyPath(typeof(System.Net.Http.Json.JsonContent).Assembly.Location);
        return Private.Contains(assembly.Name) ? LoadFromAssemblyPath(Path.Combine(AppContext.BaseDirectory, assembly.Name + ".dll")) : null;
    }

    public IRunner Runner()
    {
        if (core is not null)
            LoadFromAssemblyPath(core);
        var bot = LoadFromAssemblyName(new AssemblyName("Mira.Skua.Bot"));
        runner = (IRunner)Activator.CreateInstance(bot.GetType("Mira.Skua.Bot.Runner", throwOnError: true)!)!;
        Unloading += _ => runner = null;
        return runner;
    }

    private static bool Contain(Exception error)
    {
        var owner = new StackTrace(error).GetFrames()
            .Select(frame => frame.GetMethod()?.Module.Assembly)
            .Select(assembly => assembly is null ? null : GetLoadContext(assembly))
            .OfType<RunContext>()
            .FirstOrDefault();
        if (owner is null)
            return false;
        owner.runner?.Fault(error);
        return true;
    }
}
