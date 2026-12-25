using System.Collections.Concurrent;
using Skua.Core.Models.Items;
using Skua.Core.Models.Monsters;

namespace Mira.Skua.Bot.Members;

internal readonly record struct CombatRun(CancellationToken Token, CancellationToken? ReleaseWith, Func<int, bool>? Collect = null)
{
    public bool Farming => Collect is not null;
    public bool Continue() => !Token.IsCancellationRequested && (Collect?.Invoke(0) ?? true);

    public void WaitWhilePlaying(MiraBot bot, Func<bool> done, int retries = -1)
    {
        for (var attempt = 0; Continue() && bot.Player.Playing; attempt++)
        {
            if (!Continue() || done() || (retries > 0 && attempt >= retries) || !Delay(bot.Wait.WAIT_SLEEP))
                return;
        }
    }

    public bool Delay(int milliseconds)
    {
        if (milliseconds <= 0)
            return Continue();
        return Collect?.Invoke(milliseconds) ?? !Token.WaitHandle.WaitOne(milliseconds);
    }
}

internal abstract class Farming(Game game, MiraBot bot)
{
    protected Game Game { get; } = game;
    protected MiraBot Bot { get; } = bot;

    protected List<Monster> Available => Game.Send<List<Monster>>(Request.CallbackAvailableMonsters()) ?? [];

    protected void Run(CancellationToken? token, Action<CombatRun> fight)
    {
        if (Bot.ShouldExit || token is { IsCancellationRequested: true })
            return;
        using var parent = token.HasValue ? Game.BeginCall() : default;
        var cancel = token.GetValueOrDefault();
        using var scope = Game.ScopeCalls(cancel);
        try
        {
            fight(new(Game.Calls, token.HasValue ? parent.Token : null));
        }
        catch (OperationCanceledException) when (cancel.IsCancellationRequested && !parent.Token.IsCancellationRequested)
        {
        }
    }

    public void ForItem(IEnumerable<string> names, string item, int quantity, bool tempItem = false) =>
        ForItem(string.Join('|', names), item, quantity, tempItem);

    public void ForItems(IEnumerable<string> names, IEnumerable<string> items, IEnumerable<int> quantities, bool tempItems = false) =>
        ForItems(string.Join('|', names), items, quantities, tempItems);

    public void ForItems(IEnumerable<string> names, IEnumerable<string> items, IEnumerable<int> quantities, IEnumerable<bool> tempItems) =>
        ForItems(string.Join('|', names), items, quantities, tempItems);

    public void ForItems(string name, IEnumerable<string> items, IEnumerable<int> quantities, bool tempItems = false)
    {
        var goals = items.ToArray();
        CollectAll(name, goals, quantities.ToArray(), Enumerable.Repeat(tempItems, goals.Length).ToArray());
    }

    public void ForItems(string name, IEnumerable<string> items, IEnumerable<int> quantities, IEnumerable<bool> tempItems) =>
        CollectAll(name, items.ToArray(), quantities.ToArray(), tempItems.ToArray());

    private void CollectAll(string name, string[] items, int[] quantities, bool[] temporary)
    {
        if (items.Length != quantities.Length || items.Length != temporary.Length)
        {
            Bot.Log("Item count does not match quantity/temp item count.");
            return;
        }
        for (var i = 0; i < items.Length && !Bot.ShouldExit; i++)
            ForItem(name, items[i], quantities[i], temporary[i]);
    }

    protected abstract void Farm(string[] names, CombatRun run);
    protected abstract bool StayInCell { get; }

    private enum Notice { Drop, Recount, Complete, Return }

    public void ForItem(string name, string item, int quantity, bool tempItem = false)
    {
        if (Bot.ShouldExit)
            return;
        using var call = Game.BeginCall();
        var calls = call.Token;
        var home = "";
        var pad = "";
        var notices = new Lazy<BlockingCollection<(Notice Kind, int Id)>>();
        var closed = false;
        var complete = false;
        HashSet<int>? pickups = null;

        bool GoalMet()
        {
            var held = quantity == 0 || Game.Send<bool>(Request.CallbackHasItem(item, quantity, tempItem));
            calls.ThrowIfCancellationRequested();
            return held;
        }

        void Notify(Notice notice, int id = 0)
        {
            lock (notices)
                if (!closed)
                    notices.Value.Add((notice, id));
        }

        void Drop(ItemBase drop, bool added, int count)
        {
            if (!string.Equals(drop.Name, item, StringComparison.OrdinalIgnoreCase))
                return;
            if (!added)
                Notify(Notice.Drop, drop.ID);
            else
                Notify(!drop.Temp && !tempItem && count >= quantity ? Notice.Complete : Notice.Recount, drop.ID);
        }

        void PickedUp(int id) => Notify(Notice.Recount, id);
        void Recount() => Notify(Notice.Recount);

        void Move(string map, string cell, string destinationPad)
        {
            if (!string.Equals(cell, home, StringComparison.OrdinalIgnoreCase))
                Notify(Notice.Return);
        }

        // Keep game calls and failures on the script thread, even during a long combat wait.
        bool Collect(int delay)
        {
            if (complete || delay == 0 && (!notices.IsValueCreated || notices.Value.Count == 0))
                return !complete;
            var until = Environment.TickCount64 + delay;
            var recount = false;
            while (notices.Value.TryTake(out var notice, delay, calls))
            {
                switch (notice.Kind)
                {
                    case Notice.Complete:
                        complete = true;
                        return false;
                    case Notice.Return:
                        Bot.Map.Jump(home, pad);
                        break;
                    case Notice.Drop:
                        (pickups ??= []).Add(notice.Id);
                        recount = true;
                        break;
                    case Notice.Recount:
                        pickups?.Remove(notice.Id);
                        recount = true;
                        break;
                }
                while (pickups is { Count: > 0 } && notices.Value.Count == 0)
                {
                    var id = pickups.First();
                    pickups.Remove(id);
                    Bot.Drops.Pickup(id);
                }
                if (recount && notices.Value.Count == 0)
                {
                    complete = GoalMet();
                    if (complete)
                        return false;
                    recount = false;
                }
                delay = (int)Math.Max(0, until - Environment.TickCount64);
            }
            return true;
        }

        Bot.EventSource.UnresolvedAdditions += Recount;
        Bot.EventSource.PickedUp += PickedUp;
        Bot.EventSource.Loot += Drop;
        try
        {
            if (GoalMet() || !Collect(0))
                return;
            if (StayInCell)
            {
                home = Bot.Player.Cell;
                pad = Bot.Player.Pad;
                Bot.EventSource.Movement += Move;
            }
            Farm(name.Split('|'), new(calls, Game.WorkerCalls ?? Game.Stopping, Collect));
        }
        finally
        {
            Bot.EventSource.UnresolvedAdditions -= Recount;
            Bot.EventSource.PickedUp -= PickedUp;
            Bot.EventSource.Loot -= Drop;
            if (StayInCell)
                Bot.EventSource.Movement -= Move;
            lock (notices) closed = true;
            if (notices.IsValueCreated)
                notices.Value.Dispose();
        }
    }
}
