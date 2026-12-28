using CommunityToolkit.Mvvm.Messaging;
using Skua.Core.Interfaces;
using Skua.Core.Messaging;
using Skua.Core.Models.Skills;
using Skua.Core.Skills;

namespace Mira.Skua.Bot.Members;

internal sealed class Skills(MiraBot bot, IAdvancedSkillContainer rotations, Game game) : IScriptSkill
{
    private const int TargetChanged = 0;
    private static readonly TimeSpan StopLimit = TimeSpan.FromMilliseconds(250);
    internal int StopFallbackMs { get; set; } = 10_000;
    private sealed record Timeout(int Value, bool Milliseconds);

    private sealed class Worker(ISkillProvider provider)
    {
        public readonly CancellationTokenSource Cancellation = new();
        public volatile ISkillProvider Provider = provider;
        public Task Loop = null!;
        public Task? Shutdown;
        public int? Rank;
        public SkillInfo[] Slots = [];

        public async Task StopLoopAsync()
        {
            using (Cancellation)
                await Task.WhenAll(Cancellation.CancelAsync(), Loop).ConfigureAwait(false);
        }
    }

    private readonly object gate = new();
    private readonly ManualResetEventSlim resumed = new(true);
    private volatile Timeout timeout = new(-1, false);
    private volatile ISkillProvider? active;
    private ISkillProvider? overrideProvider;
    private volatile bool counterActive;
    private Worker? worker;

    public ISkillProvider BaseProvider { get; private set; } = null!;
    public ISkillProvider? OverrideProvider { get => overrideProvider; set => Update(() => overrideProvider = value); }
    public SkillUseMode SkillUseMode { get; set => Update(() => field = value); }
    public int SkillInterval { get; set => Update(() => field = value); } = AdvancedSkill.TickMs;
    private int Interval => Math.Max(1, SkillInterval);

    public int SkillTimeout
    {
        get
        {
            var limit = timeout;
            int interval = Interval;
            return limit.Milliseconds && limit.Value > 0 ? (int)(((long)limit.Value + interval - 1) / interval) : limit.Value;
        }
        set => Update(() => timeout = new(value, false));
    }

    public int SkillTimeoutMs
    {
        get
        {
            var limit = timeout;
            return limit.Milliseconds || limit.Value <= 0 ? limit.Value : (int)Math.Min(int.MaxValue, (long)limit.Value * Interval);
        }
        set => Update(() => timeout = new(value, true));
    }

    public bool CanUseSkill(int index) => game.Send<bool>(Request.CombatCanUseSkill(index));
    public int SkillCooldownRemaining(int index) => (int)(game.Send(Request.CombatSkillCooldown(index))?.GetValue<double>() ?? 0);
    public int GlobalCooldownRemaining() => game.Send<int>(Request.CallbackGlobalCooldownRemaining());
    public bool UseSkill(int index) => game.Counters.Pause is null && game.Send<bool>(Request.CombatUseSkill(index));

    private bool CallerRetired => game.WorkerCalls is { IsCancellationRequested: true };

    private void Update(Action change)
    {
        lock (gate)
        {
            if (!CallerRetired)
                change();
        }
    }

    public void SetProvider(ISkillProvider provider) => Update(() => active = overrideProvider = provider);

    public void UseBaseProvider() => Update(() => active = BaseProvider);

    private AdvancedSkillProvider Rotation(string text, bool reset = false)
    {
        var provider = new AdvancedSkillProvider(bot.Player, bot.Self, bot.Target, bot.Combat, bot.Flash);
        provider.Load(text);
        provider.ResetOnTarget = reset;
        return provider;
    }

    public void LoadAdvanced(string skills, int skillTimeout = -1, SkillUseMode skillMode = SkillUseMode.UseIfAvailable)
    {
        OverrideProvider = Rotation(skills);
        SkillUseMode = skillMode;
        SkillTimeout = skillTimeout;
    }

    public void LoadAdvanced(string className, string mode, bool autoEquip = true)
    {
        if (Enum.TryParse<ClassUseMode>(mode, true, out var parsed))
            LoadAdvanced(className, autoEquip, parsed);
        else
            Generic();
    }

    public void LoadAdvanced(string className, bool autoEquip, ClassUseMode useMode = ClassUseMode.Base)
    {
        if (CallerRetired)
            return;
        if (string.Equals(className, "Generic", StringComparison.OrdinalIgnoreCase))
        {
            Generic();
            return;
        }
        if (autoEquip)
        {
            bot.Inventory.EquipItem(className);
            bot.Wait.ForItemEquip(className);
        }

        var matches = rotations.LoadedSkills.Where(skill => string.Equals(skill.ClassName, className, StringComparison.OrdinalIgnoreCase));
        if ((matches.FirstOrDefault(skill => skill.ClassUseMode == useMode) ?? matches.FirstOrDefault()) is not { } chosen)
        {
            Generic();
            return;
        }
        OverrideProvider = Rotation(chosen.Skills, chosen.ResetComboOnTargetChange);
        SkillTimeoutMs = chosen.SkillTimeoutMs;
        SkillUseMode = chosen.SkillUseMode;
    }

    private void Generic()
    {
        OverrideProvider = Rotation(new AdvancedSkill().Skills);
        SkillUseMode = SkillUseMode.UseIfAvailable;
    }

    public bool TimerRunning
    {
        get { lock (gate) return worker is not null; }
    }

    public void Pause() => Update(resumed.Reset);
    public void Resume() => Update(resumed.Set);

    public void Start()
    {
        lock (gate)
        {
            if (CallerRetired || game.Stopping.IsCancellationRequested)
                return;
            BaseProvider ??= Rotation(new AdvancedSkill().Skills);
            active = OverrideProvider ?? BaseProvider;
            if (worker is not null)
                return;
            resumed.Set();
            counterActive = false;
            var current = worker = new Worker(active);
            StrongReferenceMessenger.Default.Register<Skills, CounterAttackMessage, int>(this, (int)MessageChannels.GameEvents,
                static (skills, message) => skills.CounterAttack(message));
            current.Loop = Task.Factory.StartNew(() => Run(current), CancellationToken.None,
                TaskCreationOptions.LongRunning, TaskScheduler.Default);
        }
    }

    private void CounterAttack(CounterAttackMessage message)
    {
        counterActive = !message.Faded;
        if (message.Faded)
            bot.Combat.StopAttacking = false;
    }

    private void WaitForAttacks(CancellationToken cancel)
    {
        const int counterLimitMs = 30_000;
        var combat = (Combat)bot.Combat;
        while (true)
        {
            if (game.Counters.Pause is { } counter)
            {
                counter.Wait(cancel);
                continue;
            }
            if (combat.AttackPause is not { } pause)
                return;
            if (pause.Wait(StopFallbackMs, cancel))
                continue;
            if (counterActive && pause.Wait(counterLimitMs - StopFallbackMs, cancel))
                continue;
            combat.ResumeAttacks(pause);
        }
    }

    public void Stop() => Stop(scriptStopping: false);

    private void Stop(bool scriptStopping)
    {
        Task shutdown;
        bool initiate = false;
        lock (gate)
        {
            if (worker is not { } current || (!scriptStopping && CallerRetired))
                return;
            if (current.Shutdown is null)
            {
                initiate = true;
                var loop = current.StopLoopAsync();
                var provider = current.Provider;
                current.Shutdown = new Task(() => FinishStop(loop, provider), TaskCreationOptions.LongRunning);
            }
            shutdown = current.Shutdown;
            if (scriptStopping || game.WorkerCalls.HasValue)
            {
                if (initiate)
                    shutdown.Start(TaskScheduler.Default);
                return;
            }
        }
        if (initiate)
            shutdown.RunSynchronously(TaskScheduler.Default);
        shutdown.GetAwaiter().GetResult();
    }

    private void FinishStop(Task loop, ISkillProvider provider)
    {
        try
        {
            Action stop = provider.Stop;
            var rotation = provider is AdvancedSkillProvider advanced && stop == advanced.Stop ? advanced : null;
            if (ReferenceEquals(rotation?.Combat, bot.Combat))
            {
                if (Task.WaitAny([loop], StopLimit) == -1)
                {
                    _ = CheckShutdown(loop);
                    return;
                }
                loop.GetAwaiter().GetResult();
                game.WorkerCalls = game.Stopping;
                stop();
                return;
            }

            StopCustomProvider(loop, stop, rotation);
        }
        catch (OperationCanceledException) when (game.Stopping.IsCancellationRequested)
        {
        }
        finally
        {
            lock (gate)
            {
                StrongReferenceMessenger.Default.Unregister<CounterAttackMessage, int>(this, (int)MessageChannels.GameEvents);
                worker = null;
            }
        }
    }

    private void StopCustomProvider(Task loop, Action stop, AdvancedSkillProvider? rotation)
    {
        var calls = new CancellationTokenSource();
        using var stopping = game.Stopping.UnsafeRegister(_ => calls.CancelAsync(), null);
        var ready = rotation is null ? Task.CompletedTask : loop;
        var notification = ready.ContinueWith(_ =>
        {
            game.WorkerCalls = calls.Token;
            try
            {
                if (rotation is null)
                    stop();
                else
                    rotation.CancelAttacks(calls.Token);
            }
            finally
            {
                calls.Cancel();
            }
        }, CancellationToken.None, TaskContinuationOptions.LongRunning, TaskScheduler.Default);
        var stopped = Task.WhenAll(loop, notification);
        if (Task.WaitAny([stopped], StopLimit) == -1)
        {
            _ = CheckShutdown(Task.WhenAll(stopped, calls.CancelAsync()));
            return;
        }
        stopped.GetAwaiter().GetResult();
        rotation?.OnPlayerDeath();
    }

    private async Task CheckShutdown(Task shutdown)
    {
        // A provider may sleep past the rotation's short stop budget.
        await Task.WhenAny(shutdown, Task.Delay(Runner.Cleanup)).ConfigureAwait(false);
        if (!shutdown.IsCompleted)
            game.Retire();
    }

    private void Run(Worker current)
    {
        Thread.CurrentThread.Name = "Mira skills";
        var cancel = current.Cancellation.Token;
        using var registration = game.Stopping.UnsafeRegister(_ => Stop(scriptStopping: true), null);
        game.WorkerCalls = cancel;
        AdvancedSkillProvider.Worker = (cancel, resumed);
        bool warned = false;
        while (!cancel.IsCancellationRequested)
        {
            int delay;
            try
            {
                resumed.Wait(cancel);
                WaitForAttacks(cancel);
                if (!resumed.IsSet)
                    continue;
                delay = Turn(current, cancel);
                if (delay == TargetChanged && CanContinue(cancel))
                    delay = Turn(current, cancel);
                warned = false;
            }
            catch (Exception error)
            {
                if (cancel.IsCancellationRequested || game.Stopping.IsCancellationRequested)
                    return;
                if (!warned)
                {
                    game.Warn($"Skill rotation failed with {error.GetType().Name}. {error.Message}");
                    warned = true;
                }
                delay = Interval;
            }
            if (cancel.WaitHandle.WaitOne(delay == TargetChanged ? Interval : delay))
                return;
        }
    }

    private int Turn(Worker current, CancellationToken cancel)
    {
        var provider = current.Provider = active!;
        // Custom callbacks can change the target or block. Sample readiness after they return.
        bool checkReset = provider.GetType() != typeof(AdvancedSkillProvider) || provider.ResetOnTarget;
        if (checkReset && !bot.Player.Alive)
            provider.OnPlayerDeath();
        bool ignoreTarget = bot.Options.AttackWithoutTarget;
        if (checkReset && provider.OnTargetReset())
            return TargetChanged;

        var state = game.Send(Request.CallbackSkillTurn(ignoreTarget))!;
        if (!checkReset && !state["alive"]!.GetValue<bool>())
            provider.OnPlayerDeath();
        if (!state["ready"]!.GetValue<bool>())
            return Interval;
        int global = (int)state["cooldown"]!.GetValue<double>();
        if (global > 0)
            return Math.Min(global, Interval);

        int rank = (int)state["rank"]!.GetValue<double>();
        if (rank != current.Rank || current.Slots.Length == 0)
        {
            current.Slots = bot.Player.Skills ?? [];
            current.Rank = rank;
        }
        int delay = TrySkills(provider, current.Slots, ignoreTarget, cancel);
        if (delay == TargetChanged || !resumed.IsSet)
            return delay;
        global = GlobalCooldownRemaining();
        return global > 0 ? Math.Min(global, Interval) : delay;
    }

    private bool Ready(int skill, bool ignoreTarget) =>
        ignoreTarget ? game.Send<bool>(Request.CallbackCanUseSkill(skill, true)) : CanUseSkill(skill);

    private bool CanContinue(CancellationToken cancel)
    {
        resumed.Wait(cancel);
        return !bot.Combat.StopAttacking;
    }

    private int TrySkills(ISkillProvider provider, SkillInfo[] slots, bool ignoreTarget, CancellationToken cancel)
    {
        bool wait = SkillUseMode == SkillUseMode.WaitForCooldown;
        int delay = Interval;
        int count = Math.Max(1, provider.SkillCount);
        for (int attempt = 0; attempt < count && CanContinue(cancel); attempt++)
        {
            if (attempt > 0 && provider.OnTargetReset())
                return TargetChanged;
            var (step, skill) = provider.GetNextSkill();
            if (skill < 0)
                break;
            bool ready = Ready(skill, ignoreTarget);
            if (!wait && !ready)
            {
                int remaining = SkillCooldownRemaining(skill);
                if (remaining > 0)
                    delay = Math.Min(delay, remaining);
                continue;
            }

            bool? decision = provider.ShouldUseSkill(step, ready);
            if (decision is null)
                continue;
            if (!decision.Value || (skill < slots.Length && !slots[skill].IsOk))
            {
                if (wait)
                    break;
                continue;
            }

            return Cast(provider, skill, ignoreTarget, wait, cancel);
        }
        return delay;
    }

    private int Cast(ISkillProvider provider, int skill, bool ignoreTarget, bool wait, CancellationToken cancel)
    {
        long start = wait ? Environment.TickCount64 : 0;
        while (CanContinue(cancel) && ReferenceEquals(provider, active))
        {
            if (wait && provider.OnTargetReset())
                return TargetChanged;
            bool ready = Ready(skill, ignoreTarget);
            if (!resumed.IsSet)
                continue;
            if (ready)
            {
                if (!bot.Combat.StopAttacking)
                    UseSkill(skill);
                return Interval;
            }
            if (!wait)
                break;
            int cooldown = SkillCooldownRemaining(skill);
            if (cooldown <= 0)
            {
                wait = false;
                continue;
            }
            int timeoutMs = SkillTimeoutMs;
            long left = timeoutMs > 0 ? timeoutMs - (Environment.TickCount64 - start) : int.MaxValue;
            if (left <= 0 || cancel.WaitHandle.WaitOne((int)Math.Min(left, Math.Min(Interval, cooldown))))
                return Interval;
        }
        return Interval;
    }
}
