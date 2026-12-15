using System.Text;
using Mira.Skua.Bot;

namespace Mira.Skua.Tests;

public class PaceTests
{
    private const int Stalled = Pace.Chunk * Pace.Tolerated;
    private static readonly TimeSpan Stall = new(Pace.Chunk * TimeSpan.TicksPerSecond / Pace.PerSecond);

    private sealed class Clock : TimeProvider
    {
        private long now;

        public override long TimestampFrequency => TimeSpan.TicksPerSecond;

        public override long GetTimestamp() => now;

        public void Advance(TimeSpan time) => now += time.Ticks;
    }

    private readonly Clock clock = new();
    private readonly Pace pace;

    public PaceTests() => pace = new(clock);

    private TimeSpan Read(string question, string answer = "same")
    {
        var delay = pace.Delay();
        clock.Advance(delay);
        pace.Answered(Encoding.UTF8.GetBytes(question), Encoding.UTF8.GetBytes(answer));
        return delay;
    }

    private TimeSpan Reads(int count)
    {
        var delayed = TimeSpan.Zero;
        for (var read = 0; read < count; read++)
            delayed += Read("cell");
        return delayed;
    }

    private void SpendTheBurst() => Assert.Equal(TimeSpan.Zero, Reads(Pace.Burst + 1));

    [Fact]
    public void Repeated_reads_past_the_burst_are_held_to_the_refill_rate()
    {
        SpendTheBurst();

        Assert.Equal(TimeSpan.FromSeconds(4), Reads(Pace.PerSecond * 4));
    }

    [Fact]
    public void A_pause_buys_back_repeated_reads()
    {
        SpendTheBurst();
        clock.Advance(TimeSpan.FromSeconds(1));

        Assert.Equal(TimeSpan.Zero, Reads(Pace.PerSecond));
        Assert.Equal(Stall, Read("cell"));
    }

    [Fact]
    public void A_new_question_buys_repeated_reads()
    {
        SpendTheBurst();

        Assert.Equal(Stall, Read("quest"));
        Assert.Equal(TimeSpan.Zero, Reads(Pace.Chunk + Pace.Earned));
        Assert.Equal(Stall, Read("cell"));
    }

    [Fact]
    public void A_loop_that_keeps_asking_new_questions_is_never_slowed()
    {
        var delayed = TimeSpan.Zero;
        for (var quest = 0; quest < Pace.Burst; quest++)
            delayed += Read($"quest {quest}") + Reads(Pace.Earned);

        Assert.Equal(TimeSpan.Zero, delayed);
    }

    [Fact]
    public void A_read_that_keeps_returning_something_new_is_never_slowed()
    {
        var delayed = TimeSpan.Zero;
        for (var gold = 0; gold < Pace.Burst * 2; gold++)
            delayed += Read("gold", $"{gold}");

        Assert.Equal(TimeSpan.Zero, delayed);
    }

    [Fact]
    public void A_changed_answer_costs_nothing_and_buys_nothing()
    {
        Read("gold");
        SpendTheBurst();

        Assert.Equal(Stall, Read("gold", "more"));
        Assert.Equal(TimeSpan.Zero, Reads(Pace.Chunk));
        Assert.Equal(Stall, Read("cell"));
    }

    [Fact]
    public void A_thread_counts_as_slowed_after_enough_stalls()
    {
        SpendTheBurst();
        Reads(Stalled - Pace.Chunk);
        Assert.False(pace.Slowed);

        Assert.Equal(Stall, Read("cell"));

        Assert.True(pace.Slowed);
    }

    [Fact]
    public void A_script_thread_that_spins_is_told_once_that_it_is_slowed()
    {
        var game = new Offline((_, _) => true);
        var bot = game.Bot();
        var thread = new Thread(() =>
        {
            for (var read = 0; read < Pace.Burst * 4 && game.Logs.IsEmpty; read++)
                _ = bot.Player.HasTarget;
            for (var read = 0; read < Stalled; read++)
                _ = bot.Player.HasTarget;
        });
        thread.Start();
        thread.Join();

        Assert.Equal("warn", Assert.Single(game.Logs).Level);
    }

    [Fact]
    public async Task Pool_threads_share_one_allowance()
    {
        var game = new Offline((_, _) => true);
        var bot = game.Bot();
        var cancel = TestContext.Current.CancellationToken;
        using var together = new Barrier(2);
        Task Spin() => Task.Run(() =>
        {
            together.SignalAndWait(cancel);
            for (var read = 0; read < Pace.Burst * 3 / 4 && game.Logs.IsEmpty; read++)
                _ = bot.Player.HasTarget;
        }, cancel);

        await Task.WhenAll(Spin(), Spin());

        Assert.Single(game.Logs);
    }

    [Fact]
    public void Calls_from_the_skill_worker_are_never_slowed()
    {
        var connection = new Offline((_, _) => true);
        var game = new Game(connection, CancellationToken.None);
        game.WorkerCalls = CancellationToken.None;

        for (var read = 0; read < Pace.Burst + Stalled * 2; read++)
            game.Request("player", "state", null, TestContext.Current.CancellationToken);

        Assert.Empty(connection.Logs);
    }
}
