using CommunityToolkit.Mvvm.ComponentModel;

namespace Skua.Core.ViewModels;

public class DialogViewModelBase(string title) : ObservableRecipient
{
    public string Title { get; } = title;
}

public class InputDialogViewModel(string title, string dialogHint, string textBoxHint, bool numericInputOnly)
    : DialogViewModelBase(title)
{
    public InputDialogViewModel(string title) : this(title, string.Empty) { }

    public InputDialogViewModel(string title, string dialogHint) : this(title, dialogHint, "Quantity") { }

    public InputDialogViewModel(string title, string dialogHint, string textBoxHint)
        : this(title, dialogHint, textBoxHint, true) { }

    public InputDialogViewModel(string title, bool numericInputOnly) : this(title, string.Empty, numericInputOnly) { }

    public InputDialogViewModel(string title, string dialogHint, bool numericInputOnly)
        : this(title, dialogHint, string.Empty, numericInputOnly) { }

    public string DialogHint { get; } = dialogHint;
    public string TextBoxHint { get; } = textBoxHint;
    public bool NumberOnly { get; } = numericInputOnly;

    public string DialogTextInput
    {
        get;
        set => SetProperty(ref field, value);
    } = string.Empty;
}
