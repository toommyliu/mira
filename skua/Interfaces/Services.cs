using Skua.Core.Models;
using Skua.Core.Models.Quests;

namespace Skua.Core.Interfaces;

public interface ILogService
{
    void ScriptLog(string message);
    void DebugLog(string message);
    void FlashLog(string message);
    List<string> GetLogs(LogType logType);
    void ClearLog(LogType logType);
}

public interface IDialogService
{
    void ShowMessageBox(string message, string caption);
    bool? ShowMessageBox(string message, string caption, bool yesAndNo);
    DialogResult ShowMessageBox(string message, string caption, params string[] buttons);

    bool? ShowDialog<TViewModel>(TViewModel viewModel) where TViewModel : class;
    bool? ShowDialog<TViewModel>(TViewModel viewModel, string Title) where TViewModel : class;
    bool? ShowDialog<TViewModel>(TViewModel viewModel, Action<TViewModel> callback) where TViewModel : class;
}

public interface IFileDialogService
{
    string? OpenFolder();
    string? OpenFolder(string initialDirectory);
    string? OpenFile();
    string? OpenFile(string filters);
    string? OpenFile(string initialDirectory, string filters);
    IEnumerable<string>? OpenText();

    string? Save();
    string? Save(string filters);
    string? Save(string initialDirectory, string filters);
    void SaveText(string contents);
    void SaveText(IEnumerable<string> contents);
}

public interface IQuestDataLoaderService
{
    void ClearCache();
    Task<List<QuestData>> GetFromFileAsync(string fileName);
    Task<List<QuestData>> UpdateAsync(string fileName, bool all, IProgress<string>? progress, CancellationToken token);
    Task<List<QuestData>> UpdateRangeAsync(
        string fileName, int startId, int endId, IProgress<string>? progress, CancellationToken token);
}
