namespace Skua.Core.Interfaces;

public interface IScriptSend
{
    void Packet(string packet, string type = "String");
    Task PacketSpam(string packet, string type, int delay, CancellationToken token);
    void ClientPacket(string packet, string type = "str");
    Task ClientPacketSpam(string packet, string type, int delay, CancellationToken token);

    void Whisper(string name, string message);
    void ClientWhisper(string message, string sentBy = "Skua");
    void ClientGuild(string message, string sentBy = "Skua");
    void ClientZone(string message, string sentBy = "Skua");
    void ClientServer(string message, string sentBy = "Skua");
    void ClientEvent(string message, string sentBy = "Skua");
    void ClientWarning(string message, string sentBy = "Skua");
    void ClientModerator(string message, string sentBy = "Skua");
}

public delegate void Command(params string[] arguments);

public interface IScriptSync
{
    bool RegisterCommand(string command, Command action);
    void OverrideCommand(string command, Command action);
    bool RemoveCommand(string command);
    void ClearCommands();

    void SendCommand(int id, string command, params string[] arguments);
    void SendCommandToAll(string command, params string[] arguments);
}
