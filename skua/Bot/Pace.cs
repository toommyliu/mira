namespace Mira.Skua.Bot;

internal sealed class Pace(TimeProvider time)
{
    internal const int Burst = 4096;
    internal const int PerSecond = 250;
    internal const int Earned = 32;
    internal const int Chunk = 8;
    internal const int Tolerated = 16;
    private const int Remembered = 4096;
    private const long Cost = TimeSpan.TicksPerSecond / PerSecond;

    private readonly object gate = new();
    private readonly HashSet<int> asked = [];
    private readonly HashSet<long> answered = [];
    private long banked = Burst * Cost;
    private long refilled = time.GetTimestamp();
    private int stalls;

    internal bool Slowed => Volatile.Read(ref stalls) >= Tolerated;

    internal TimeSpan Delay()
    {
        lock (gate)
        {
            long now = time.GetTimestamp();
            banked = Math.Min(Burst * Cost, banked + time.GetElapsedTime(refilled, now).Ticks);
            refilled = now;
            if (banked >= Cost)
                return TimeSpan.Zero;
            stalls++;
            return new TimeSpan(Chunk * Cost - banked);
        }
    }

    internal void Answered(byte[] request, ReadOnlySpan<byte> reply)
    {
        var question = new HashCode();
        question.AddBytes(request);
        var answer = new HashCode();
        answer.AddBytes(reply);
        int about = question.ToHashCode();
        long exchange = (long)about << 32 | (uint)answer.ToHashCode();
        lock (gate)
        {
            if (answered.Count >= Remembered)
            {
                asked.Clear();
                answered.Clear();
            }
            bool repeated = !answered.Add(exchange);
            if (asked.Add(about))
                banked = Math.Min(Burst * Cost, banked + Earned * Cost);
            else if (repeated)
                banked -= Cost;
        }
    }
}
