namespace System.Windows.Forms;

public enum DialogResult { None, OK, Cancel, Abort, Retry, Ignore, Yes, No }

public enum MessageBoxButtons { OK, OKCancel, AbortRetryIgnore, YesNoCancel, YesNo, RetryCancel }

public enum MessageBoxIcon { None, Error = 16, Hand = 16, Stop = 16, Question = 32, Exclamation = 48, Warning = 48, Asterisk = 64, Information = 64 }

public static class MessageBox
{
    public static DialogResult Show(string text) => Show(text, string.Empty);

    public static DialogResult Show(string text, string caption) => Show(text, caption, MessageBoxButtons.OK);

    public static DialogResult Show(string text, string caption, MessageBoxButtons buttons, MessageBoxIcon icon = MessageBoxIcon.None)
    {
        var dialogs = Mira.Skua.Bot.Dialogs.Current ?? throw new InvalidOperationException("No Skua script is running.");
        switch (buttons)
        {
            case MessageBoxButtons.OK:
                dialogs.Alert(text, caption);
                return DialogResult.OK;
            case MessageBoxButtons.RetryCancel:
                return dialogs.Confirm(text, caption, "Retry", "Cancel") ? DialogResult.Retry : DialogResult.Cancel;
            case MessageBoxButtons.AbortRetryIgnore:
                return dialogs.Choose(text, caption, ["Abort", "Retry", "Ignore"]).Value switch
                {
                    1 => DialogResult.Retry,
                    2 => DialogResult.Ignore,
                    _ => DialogResult.Abort,
                };
            case MessageBoxButtons.YesNoCancel:
                return dialogs.Choose(text, caption, ["Yes", "No", "Cancel"]).Value switch
                {
                    0 => DialogResult.Yes,
                    1 => DialogResult.No,
                    _ => DialogResult.Cancel,
                };
            case MessageBoxButtons.YesNo:
                return dialogs.Confirm(text, caption, "Yes", "No") ? DialogResult.Yes : DialogResult.No;
            default:
                return dialogs.Confirm(text, caption, "OK", "Cancel") ? DialogResult.OK : DialogResult.Cancel;
        }
    }
}
