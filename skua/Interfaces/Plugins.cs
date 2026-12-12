using Skua.Core.Models;

namespace Skua.Core.Interfaces;

public interface ISkuaPlugin
{
    string Author { get; }
    string Name { get; }
    string Description { get; }
    List<IOption>? Options { get; }
    string OptionsStorage => string.Concat(Author, "_", Name).Replace(' ', '_').Trim();

    void Load(IServiceProvider provider, IPluginHelper helper);
    void Unload();
}

public interface IPluginHelper
{
    void AddMenuButton(string text, Action action);
    void RemoveMenuButton(string text);
}

public interface IPluginContainer
{
    ISkuaPlugin Plugin { get; }
    IOptionContainer OptionContainer { get; }
    string OptionsFile => Path.Combine(ClientFileSources.SkuaPluginsDIR, "options", Plugin.OptionsStorage + ".cfg");
}

public interface IPluginManager
{
    List<IPluginContainer> Containers { get; }
    IPluginContainer GetContainer<T>() where T : ISkuaPlugin;
    IPluginContainer? GetContainer(string pluginName);
    IPluginContainer? GetContainer(ISkuaPlugin plugin);

    void Initialize();
    Exception? Load(string path);
    void Unload(string pluginName);
    void Unload(ISkuaPlugin plugin);
}
