using Skua.Core.Interfaces;

namespace Mira.Skua.Bot;

public sealed class Handlers : IScriptHandlers
{
    private const int Tick = 20;
    private readonly object gate = new();
    private readonly List<(Handler Handler, long Due)> handlers = [];
    private TaskCompletionSource? firstHandler;

    public IEnumerable<IHandler> CurrentHandlers
    {
        get { lock (gate) return handlers.Select(entry => (IHandler)entry.Handler).ToList(); }
    }

    public IHandler RegisterHandler(int ticks, Func<IScriptInterface, bool> function, string name = null!)
    {
        var handler = new Handler(function, name ?? Guid.NewGuid().ToString(), ticks);
        lock (gate)
        {
            handlers.Add((handler, Environment.TickCount64 + ticks * Tick));
            firstHandler?.TrySetResult();
            firstHandler = null;
        }
        return handler;
    }

    public bool Remove(string name)
    {
        lock (gate) return handlers.RemoveAll(entry => entry.Handler.Name == name) > 0;
    }

    public bool Remove(IHandler handler)
    {
        lock (gate) return handlers.RemoveAll(entry => ReferenceEquals(entry.Handler, handler)) > 0;
    }

    public bool Remove(List<IHandler> removed)
    {
        lock (gate) return handlers.RemoveAll(entry => removed.Contains(entry.Handler)) > 0;
    }

    public void Clear()
    {
        lock (gate) handlers.Clear();
    }

    public void Run(IScriptInterface bot, CancellationToken stopping)
    {
        while (!stopping.IsCancellationRequested)
        {
            Task? registered;
            lock (gate)
            {
                registered = handlers.Count == 0
                    ? (firstHandler ??= new(TaskCreationOptions.RunContinuationsAsynchronously)).Task
                    : null;
            }
            if (registered is not null)
            {
                try { registered.Wait(stopping); }
                catch (OperationCanceledException) when (stopping.IsCancellationRequested) { return; }
            }
            if (stopping.WaitHandle.WaitOne(Tick))
                return;

            List<Handler>? due = null;
            lock (gate)
            {
                var now = Environment.TickCount64;
                for (int index = 0; index < handlers.Count; index++)
                {
                    var (handler, at) = handlers[index];
                    if (at > now)
                        continue;
                    (due ??= []).Add(handler);
                    handlers[index] = (handler, now + handler.Ticks * Tick);
                }
            }
            if (due is null)
                continue;
            foreach (var handler in due)
            {
                try
                {
                    if (!handler.Function(bot))
                        Remove(handler);
                }
                catch (Exception error)
                {
                    Faults.Failed(handler.Name, error);
                }
            }
        }
    }

    private sealed record Handler(Func<IScriptInterface, bool> Function, string Name, int Ticks) : IHandler;
}
