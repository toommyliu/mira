using System.ComponentModel;

namespace Skua.Core.Interfaces;

public interface IScriptStatus
{
    string LoadedScript { get; }
    string CompiledScript { get; }
    IScriptOptionContainer? Config { get; set; }
    bool ScriptRunning { get; }
    bool ShouldExit { get; }

    void SetLoadedScript(string path);
    Task<Exception?> StartScript();
    ValueTask StopScript(bool runScriptStoppingEvent = true);
    Task RestartScriptAsync();
}

public interface IScriptManager : IScriptStatus, INotifyPropertyChanged
{
    CancellationTokenSource? ScriptCts { get; }
    object? Compile(string source);
    void LoadScriptConfig(object? script);
    new void SetLoadedScript(string path);
    new Task<Exception?> StartScript();
}

public interface IScriptInterfaceManager
{
    void Initialize();
    Task StopTimerAsync();
}

public interface IHandler
{
    string Name { get; }
    int Ticks { get; }
    Func<IScriptInterface, bool> Function { get; }
}

public interface IScriptHandlers
{
    IEnumerable<IHandler> CurrentHandlers { get; }
    IHandler RegisterHandler(int ticks, Func<IScriptInterface, bool> function, string name = null!);

    IHandler RegisterHandler(int ticks, Action<IScriptInterface> function, string name = null!) =>
        RegisterHandler(ticks, Callback(function, repeat: true), name);

    IHandler RegisterOnce(int ticks, Action<IScriptInterface> function, string name = null!) =>
        RegisterHandler(ticks, Callback(function, repeat: false), name);

    private static Func<IScriptInterface, bool> Callback(Action<IScriptInterface> action, bool repeat) => bot =>
    {
        action(bot);
        return repeat;
    };

    bool Remove(IHandler handler);
    bool Remove(List<IHandler> handlers);
    bool Remove(string name);
    void Clear();
}
