using Mira.Skua.Protocol;
using Skua.Core.Interfaces;
using Skua.Core.Models;

namespace Mira.Skua.Bot.Members;

public sealed class Wait(Game game, MiraBot bot) : IScriptWait
{
    public int WAIT_SLEEP { get; set; } = 100;
    public bool OverrideTimeout { get; set; }
    public int PlayerActionTimeout { get; set; } = 15;
    public int DropActionTimeout { get; set; } = 10;
    public int GameActionTimeout { get; set; } = 40;
    public int ItemActionTimeout { get; set; } = 14;
    public int MapActionTimeout { get; set; } = 25;
    public int MonsterActionTimeout { get; set; } = 15;
    public int QuestActionTimeout { get; set; } = 14;

    public bool For(Func<object> function, object value, int timeout = 10) =>
        ForTrue(() => Equals(function(), value), timeout);

    public ValueTask<bool> ForAsync(Func<object> function, object value, int timeout = 10, CancellationToken token = default) =>
        ForTrueAsync(() => Equals(function(), value), timeout, token: token);

    public bool ForTrue(Func<bool> predicate, int timeout, int sleepOverride = -1) =>
        ForTrue(predicate, null, timeout, sleepOverride);

    public bool ForTrue(Func<bool> predicate, Action? loopFunction, int timeout, int sleepOverride = -1) =>
        Poll(predicate, loopFunction, timeout, sleepOverride, default);

    public bool ForTrue(Func<bool> predicate, Action? loopFunction, int sleepOverride, CancellationToken token) =>
        Poll(predicate, loopFunction, 0, sleepOverride, token);

    private bool Poll(Func<bool> predicate, Action? retry, int timeout, int sleep, CancellationToken token)
    {
        var parent = game.Calls;
        using var scope = game.ScopeCalls(token);
        var cancellation = game.Calls;
        try
        {
            for (var retries = 0; !predicate() && !bot.ShouldExit && !cancellation.IsCancellationRequested; retries++)
            {
                if (timeout > 0 && retries == timeout)
                    return false;
                retry?.Invoke();
                if (cancellation.WaitHandle.WaitOne(sleep == -1 ? WAIT_SLEEP : sleep) && !bot.ShouldExit)
                    return true;
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested && !parent.IsCancellationRequested)
        {
            return true;
        }
        return true;
    }

    public ValueTask<bool> ForTrueAsync(Func<bool> predicate, int timeout, int sleepOverride = -1, CancellationToken token = default) =>
        ForTrueAsync(predicate, null, timeout, sleepOverride, token);

    public async ValueTask<bool> ForTrueAsync(Func<bool> predicate, Action? loopFunction, int timeout, int sleepOverride = -1,
        CancellationToken token = default)
    {
        try
        {
            using var scope = game.ScopeCalls(token);
            var cancellation = game.Calls;
            for (var retries = 0; !predicate() && !bot.ShouldExit && !cancellation.IsCancellationRequested; retries++)
            {
                if (timeout > 0 && retries == timeout)
                    return false;
                loopFunction?.Invoke();
                await Task.Delay(sleepOverride == -1 ? WAIT_SLEEP : sleepOverride, cancellation);
            }
            return true;
        }
        catch (Exception)
        {
            return false;
        }
    }

    private int Limit(int requested, int configured) => OverrideTimeout ? configured : requested;

    private bool WhilePlaying(Func<bool> done, int timeout, int delay = -1) =>
        ForTrue(() => !bot.Player.Playing || done(), timeout, delay);

    public bool ForCombatExit(int timeout = 10)
    {
        game.Calls.ThrowIfCancellationRequested();
        if (bot.ShouldExit)
            return true;
        var checks = Limit(timeout, PlayerActionTimeout);
        long? timeoutMs = checks > 0 ? (long)checks * Math.Max(0, WAIT_SLEEP) : null;
        try
        {
            return game.Request("player", "waitForCombatExit", new { timeoutMs })!.GetValue<bool>();
        }
        catch (MiraException)
        {
            return true;
        }
    }

    public bool ForFullyRested(int timeout = -1) =>
        WhilePlaying(() => bot.Player.Health >= bot.Player.MaxHealth && bot.Player.Mana >= bot.Player.MaxMana, timeout);

    public bool ForPlayerPosition(int x, int y, int timeout = 10) =>
        WhilePlaying(() => bot.Player.X == x && bot.Player.Y == y, Limit(timeout, PlayerActionTimeout));

    public bool ForCellChange(string name) =>
        WhilePlaying(() => string.Equals(bot.Player.Cell, name, StringComparison.OrdinalIgnoreCase), Limit(WAIT_SLEEP / 4, MapActionTimeout));

    public bool ForMapLoad(string name, int timeout = 20)
    {
        var map = name.Split('-', 2)[0];
        var checks = Limit(timeout, MapActionTimeout);
        return ForTrue(() => string.Equals(bot.Map.Name, map, StringComparison.OrdinalIgnoreCase), checks)
            && WhilePlaying(() => bot.Map.Loaded, checks);
    }

    private static string ActionKey(GameActions action)
    {
        if (action == GameActions.Transfer)
            return "tfer";
        var name = Enum.GetName(action) ?? throw new KeyNotFoundException();
        return char.ToLowerInvariant(name[0]) + name[1..];
    }

    public bool IsActionAvailable(GameActions action) => IsActionAvailable(ActionKey(action));

    public bool IsActionAvailable(string action) =>
        bot.Player.Playing && bot.Flash.GetGameObject<GameActionLock?>($"world.lock.{action}") is { } actionLock
        && DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() - actionLock.TS >= actionLock.CD;

    public bool ForActionCooldown(GameActions action, int timeout = 40) => ForActionCooldown(ActionKey(action), timeout);

    public bool ForActionCooldown(string action, int timeout = 40) =>
        ForTrue(() => IsActionAvailable(action), Limit(timeout, GameActionTimeout));

    public bool ForSkillCooldown(int index, int timeout = 50) => ForTrue(() => bot.Skills.CanUseSkill(index), timeout);

    public bool ForMonsterDeath(int timeout = -1) =>
        ForTrue(() => !bot.Player.Playing || !bot.Player.HasTarget, bot.Combat.UntargetSelf, timeout, WAIT_SLEEP / 5);

    public bool ForMonsterSpawn(string name, int timeout = 10) =>
        WhilePlaying(() => bot.Monsters.Exists(name), Limit(timeout, MonsterActionTimeout));

    public bool ForMonsterSpawn(int id, int timeout = 10) =>
        WhilePlaying(() => bot.Monsters.Exists(id), Limit(timeout, MonsterActionTimeout));

    public bool ForQuestLoad(int id, int timeout = 20) =>
        WhilePlaying(() => bot.Quests.TryGetQuest(id, out var quest) && quest?.ID == id, timeout);

    public bool ForQuestLoad(int startId, int endId, int timeout = 20)
    {
        var initial = bot.Quests.Tree.Count;
        return WhilePlaying(() =>
        {
            var quests = bot.Quests.Tree;
            return quests.Count > initial || quests.Exists(quest => quest.ID >= startId && quest.ID <= endId);
        }, timeout);
    }

    public bool ForQuestAccept(int id, int timeout = 14) =>
        WhilePlaying(() => bot.Quests.IsInProgress(id), Limit(timeout, QuestActionTimeout), WAIT_SLEEP / 2);

    public bool ForQuestComplete(int id, int timeout = 10) =>
        WhilePlaying(() => !bot.Quests.IsInProgress(id), Limit(timeout, QuestActionTimeout), WAIT_SLEEP / 2);

    public bool ForItemEquip(string name, int timeout = 10) =>
        WhilePlaying(() => bot.Inventory.GetItem(name) is null or { Equipped: true }, Limit(timeout, ItemActionTimeout));

    public bool ForItemEquip(int id, int timeout = 10) =>
        WhilePlaying(() => bot.Inventory.IsEquipped(id), Limit(timeout, ItemActionTimeout));

    private bool Transfer(Func<bool> done, int timeout) => WhilePlaying(done, Limit(timeout, ItemActionTimeout), WAIT_SLEEP / 2);

    public bool ForBankToInventory(string name, int timeout = 14) => Transfer(() => bot.Inventory.Contains(name), timeout);
    public bool ForBankToInventory(int id, int timeout = 14) => Transfer(() => bot.Inventory.Contains(id), timeout);
    public bool ForInventoryToBank(string name, int timeout = 14) => Transfer(() => !bot.Inventory.Contains(name), timeout);
    public bool ForInventoryToBank(int id, int timeout = 14) => Transfer(() => !bot.Inventory.Contains(id), timeout);
    public bool ForBankToHouseInventory(string name, int timeout = 14) => Transfer(() => bot.House.Contains(name), timeout);
    public bool ForBankToHouseInventory(int id, int timeout = 14) => Transfer(() => bot.House.Contains(id), timeout);

    public bool ForHouseInventoryToBank(string name, int timeout = 14) =>
        WhilePlaying(() => !bot.House.Contains(name), Limit(timeout, ItemActionTimeout), WAIT_SLEEP);

    public bool ForHouseInventoryToBank(int id, int timeout = 14) =>
        WhilePlaying(() => !bot.House.Contains(id), Limit(timeout, ItemActionTimeout), WAIT_SLEEP);

    public bool ForDrop(string name, int timeout = 10) => WhilePlaying(() => bot.Drops.Exists(name), Limit(timeout, DropActionTimeout));
    public bool ForDrop(int id, int timeout = 10) => WhilePlaying(() => bot.Drops.Exists(id), Limit(timeout, DropActionTimeout));
    public bool ForPickup(string name, int timeout = 10) => WhilePlaying(() => !bot.Drops.Exists(name), Limit(timeout, DropActionTimeout));
    public bool ForPickup(int id, int timeout = 10) => WhilePlaying(() => !bot.Drops.Exists(id), Limit(timeout, DropActionTimeout));

    public bool ForBankLoad(int timeout = 20) => Received(bot.EventSource.BankLoaded, timeout);
    public bool ForItemBuy(int timeout = 10) => Received(bot.EventSource.Bought, Limit(timeout, ItemActionTimeout));
    public bool ForItemSell(int timeout = 10) => Received(bot.EventSource.Sold, Limit(timeout, ItemActionTimeout));

    private bool Received(AutoResetEvent reply, int timeout)
    {
        using var call = game.BeginCall();
        return WaitHandle.WaitAny([reply, call.Token.WaitHandle], checked(timeout * WAIT_SLEEP)) == 0;
    }
}
