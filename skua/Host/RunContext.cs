using System.Diagnostics;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using System.Runtime.Loader;
using Mira.Skua.Protocol;

namespace Mira.Skua;

sealed class RunContext(string name, string? core) : AssemblyLoadContext(name, isCollectible: true)
{
    public static readonly string[] Private =
        ["Mira.Skua.Bot", "Mira.Skua.Api", "Skua.Core", "Skua.Core.Interfaces", "Skua.Core.Models", "Newtonsoft.Json", "CommunityToolkit.Mvvm"];

    public const string Core = "SkuaCore";

    // JSON, TypeDescriptor and dynamic binding cache script types. Resolve their dependencies
    // and type forwarders together so, for example, Color gets the script's own ColorConverter.
    private static readonly HashSet<string> Framework = new(StringComparer.OrdinalIgnoreCase)
    {
        "Microsoft.CSharp", "System.Text.Json", "System.Net.Http.Json",
        "System.ComponentModel.TypeConverter", "System", "System.Drawing", "netstandard",
        "System.Data.Common", "System.Data", "System.Data.DataSetExtensions",
        "System.ComponentModel.Annotations", "System.ComponentModel.DataAnnotations"
    };

    private IRunner? runner;

    public static void ContainFaults() => ExceptionHandling.SetUnhandledExceptionHandler(Contain);

    protected override Assembly? Load(AssemblyName assembly)
    {
        if (assembly.Name == Core && core is not null)
            return LoadFromAssemblyPath(core);
        if (assembly.Name is { } name && Framework.TryGetValue(name, out var canonical))
            return LoadFromAssemblyPath(Path.Combine(RuntimeEnvironment.GetRuntimeDirectory(), canonical + ".dll"));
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
