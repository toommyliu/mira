namespace Mira.Skua.Protocol;

public interface IConnection
{
    CancellationToken Stopping { get; }
    byte[]? Call(byte[] request, CancellationToken cancel);
    byte[]? Ask(byte[] dialog, CancellationToken cancel);
    void Log(string level, string text);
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
    public bool Retire { get; init; }

    public static readonly Outcome Completed = new("completed");
    public static readonly Outcome Stopped = new("stopped");

    public static Outcome Failed(Exception error) => new("failed", error.Message, error.StackTrace);
}

public sealed class MiraException(string message) : Exception(message);
