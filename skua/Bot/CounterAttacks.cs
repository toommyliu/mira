using Skua.Core.Interfaces;

namespace Mira.Skua.Bot;

internal sealed class CounterAttacks(Game game)
{
    private readonly object gate = new();
    private CounterAttackHandler? handlers;
    private int version;
    private bool enabled;
    private bool active;
    private volatile TaskCompletionSource? pause;

    internal Task? Pause => pause?.Task;
    private bool Watching => enabled || handlers is not null;

    internal event CounterAttackHandler? Changed
    {
        add { lock (gate) Update(handlers + value, enabled); }
        remove { lock (gate) Update(handlers - value, enabled); }
    }

    internal bool Enabled
    {
        get { lock (gate) return enabled; }
        set { lock (gate) Update(handlers, value); }
    }

    internal void ClearHandlers()
    {
        lock (gate) Update(null, enabled);
    }

    private void Update(CounterAttackHandler? next, bool enable)
    {
        bool watch = enable || next is not null;
        bool subscriptionChanged = watch != Watching;
        if (subscriptionChanged || enable != enabled)
        {
            int nextVersion = subscriptionChanged ? version + 1 : version;
            if (!game.Stopping.IsCancellationRequested)
                game.Send(Request.SkuaCounters(Runner.EventFeed, enable, watch ? nextVersion : null), game.Stopping);
            version = nextVersion;
            if (subscriptionChanged)
                active = false;
        }
        handlers = next;
        enabled = enable;
        ApplyPause();
    }

    // A lost batch might contain the last fade. Ask for the current state and
    // ignore any transitions still in flight from the previous subscription.
    internal void Resync()
    {
        lock (gate)
        {
            if (!Watching)
                return;
            game.Send(Request.SkuaCounters(Runner.EventFeed, enabled, version + 1), game.Stopping);
            version++;
        }
    }

    internal void Deliver(int subscription, bool faded)
    {
        CounterAttackHandler? notify;
        lock (gate)
        {
            bool started = !faded;
            if (version != subscription || active == started)
                return;
            active = started;
            ApplyPause();
            notify = handlers;
        }
        Faults.Invoke(nameof(Events.CounterAttack), notify, faded);
    }

    private void ApplyPause()
    {
        if (!enabled || !active)
        {
            var previous = pause;
            pause = null;
            previous?.SetResult();
        }
        else if (pause is null)
        {
            pause = new(TaskCreationOptions.RunContinuationsAsynchronously);
            game.Send(Request.SkuaStopForCounter(), game.Stopping);
        }
    }
}
