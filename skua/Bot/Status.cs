using Skua.Core.Interfaces;

namespace Mira.Skua.Bot;

public sealed class Status(string script, string assembly, CancellationTokenSource run) : IScriptManager
{
    private readonly Lazy<Task> cancellation = new(() => CancelRun(run));

    internal Task Cancel() => cancellation.Value;

    private static async Task CancelRun(CancellationTokenSource source)
    {
        try
        {
            await source.CancelAsync().ConfigureAwait(false);
        }
        catch (AggregateException errors)
        {
            foreach (var error in errors.Flatten().InnerExceptions)
                Faults.Failed("cancellation", error);
        }
    }

    public event System.ComponentModel.PropertyChangedEventHandler? PropertyChanged { add { } remove { } }

    public bool ShouldExit => run.IsCancellationRequested;
    public bool ScriptRunning => !run.IsCancellationRequested;
    public string LoadedScript { get; private set; } = script;
    public string CompiledScript => assembly;
    public IScriptOptionContainer? Config { get; set; }
    public bool RunStopping { get; private set; } = true;
    public CancellationTokenSource? ScriptCts => run;

    public object? Compile(string source) => throw Unsupported.Member("Manager.Compile");

    public void LoadScriptConfig(object? script) => throw Unsupported.Member("Manager.LoadScriptConfig");

    public Task RestartScriptAsync() => throw new NotSupportedException("Restart Skua scripts from Mira.");

    public Task<Exception?> StartScript() => Task.FromResult<Exception?>(new NotSupportedException("Start Skua scripts from Mira."));

    public void SetLoadedScript(string path) => LoadedScript = path;

    public ValueTask StopScript(bool runScriptStoppingEvent = true)
    {
        RunStopping = runScriptStoppingEvent;
        // Pending game calls use linked tokens. Give those callbacks time to
        // observe Stop before the caller resumes, even inside a script wait.
        if (!run.IsCancellationRequested)
            Task.WaitAny([Cancel()], TimeSpan.FromMilliseconds(250));
        return ValueTask.CompletedTask;
    }
}
