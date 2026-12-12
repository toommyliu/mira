using System.ComponentModel;
using System.Net;
using Skua.Core.Models;
using Skua.Core.Models.Servers;

namespace Skua.Core.Interfaces;

public interface IScriptServers : INotifyPropertyChanged
{
    bool IsConnected { get; }
    string LastName { get; set; }
    string LastIP { get; set; }
    List<Server> CachedServers { get; }
    List<Server> ServerList { get; }
    ValueTask<List<Server>> GetServers(bool forceUpdate = false);

    void SetLoginInfo(string username, string password);
    void Login();
    void Login(string username, string password);
    void Logout();

    bool ConnectIP(string serverIp);
    bool ConnectIP(string serverIp, int port);
    bool Connect(Server server) => ConnectIP(server.IP);

    bool Connect(string serverName)
    {
        foreach (var server in ServerList)
        {
            // Keep the second name lookup. Passing the address to ConnectIP would throw in Mira.
            if (server.Name.Contains(serverName, StringComparison.OrdinalIgnoreCase))
                return Connect(server.IP);
        }
        return false;
    }

    bool Reconnect(Server server, int loginDelay = 2000);
    bool Reconnect(string serverName, int loginDelay = 2000);
    bool ReloginIP(string ip);
    bool Relogin(string serverName);
    bool Relogin(Server server = null!);
    bool EnsureRelogin(string serverName);
    Task<bool> EnsureRelogin(string serverName, CancellationToken token);
    Task<bool> EnsureRelogin(CancellationToken token);
}

public interface ICaptureProxy : INotifyPropertyChanged
{
    bool Running { get; }
    IPEndPoint? Destination { get; set; }
    List<IInterceptor> Interceptors { get; }
    void Start();
    void Stop();
}

public interface IInterceptor
{
    int Priority { get; }
    void Intercept(MessageInfo message, bool outbound);
}
