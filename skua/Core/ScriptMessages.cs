using CommunityToolkit.Mvvm.Messaging.Messages;

namespace Skua.Core.Messaging;

public enum MessageChannels
{
    ScriptStatus = 0,
    GameEvents = 1,
    Plugins = 2
}

public sealed record ScriptStartedMessage;
public sealed record ScriptStoppingMessage;
public sealed record ScriptStoppedMessage;
public sealed record ScriptErrorMessage(Exception Exception);

public sealed class ScriptStoppingRequestMessage(Exception? exception) : AsyncRequestMessage<bool?>
{
    public Exception? Exception { get; } = exception;
}

public sealed record LoginMessage(string Username);
public sealed record LogoutMessage;
public sealed record ReloginTriggeredMessage(bool WasKicked);
public sealed record PlayerAFKMessage;
public sealed record PacketMessage(string Packet);
public sealed record ExtensionPacketMessage(dynamic Packet);

public sealed record MapChangedMessage(string Map);
public sealed record CellChangedMessage(string Map, string Cell, string Pad);
public sealed record RunToAreaMessage(string Zone);
public sealed record QuestAcceptedMessage(int QuestID);
public sealed record QuestTurninMessage(int QuestID);
public sealed record PlayerDeathMessage;
public sealed record MonsterKilledMessage(int MapID);
public sealed record CounterAttackMessage(bool Faded);
