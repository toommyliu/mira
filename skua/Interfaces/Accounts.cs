namespace Skua.Core.Interfaces;

public record ManagedAccount(string Username, string Password, string DisplayName, List<string> Tags);

public interface IScriptAccounts
{
    List<ManagedAccount> GetAllAccounts();

    List<string> GetTags();
    bool HasTag(string tag);
    bool AddTag(string tag);
    bool RemoveTag(string tag);
    void AddTags(params string[] tags);
    void RemoveTags(params string[] tags);
    void SetTags(params string[] tags);
    void ClearTags();

    List<string> GetTags(string username);
    bool HasTag(string username, string tag);
    bool AddTag(string username, string tag);
    bool RemoveTag(string username, string tag);
    bool AddTags(string username, params string[] tags);
    bool RemoveTags(string username, params string[] tags);
    bool SetTags(string username, params string[] tags);
    bool ClearTags(string username);
}
