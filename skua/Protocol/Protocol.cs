namespace Mira.Skua.Protocol;

public interface IConnection
{
    CancellationToken Stopping { get; }
    ArraySegment<byte> Call(byte[] request, CancellationToken cancel, ReplyBuffer? buffer);
    byte[]? Ask(byte[] dialog, CancellationToken cancel);
    void Log(string level, string text);
}

public sealed class ReplyBuffer
{
    private const int Limit = 256 << 10;
    private byte[]? spare;

    // A packet request can wait indefinitely. Borrow the array only when its reply arrives.
    public ArraySegment<byte> Copy(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length <= Limit && Interlocked.Exchange(ref spare, null) is { } buffer && bytes.TryCopyTo(buffer))
            return new(buffer, 0, bytes.Length);
        return bytes.ToArray();
    }

    public void Return(ArraySegment<byte> reply)
    {
        if (reply.Array is { Length: >= 4096 and <= Limit } buffer)
            Interlocked.Exchange(ref spare, buffer);
    }
}

public interface IRunner
{
    Outcome Run(Start start, IConnection connection);
    byte[] Describe(Start start);
    void Fault(Exception error);
}

public sealed record Start(long Run, string Assembly, string? Core, string Class, string Script, byte[] Options);

public sealed record Outcome(string Kind, string? Message = null, string? Stack = null)
{
    public static readonly Outcome Completed = new("completed");
    public static readonly Outcome Stopped = new("stopped");

    public static Outcome Failed(Exception error) => new("failed", error.Message, error.StackTrace);
}

public sealed class MiraException(string message) : Exception(message);
