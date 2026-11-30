using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin native UI dialog facade backed by Rust ABI 2.2 <c>vn_setup_show_message_utf8</c>.
/// </summary>
internal static class SetupDialogs
{
    private const int DialogResultYes = 6;

    internal static bool ConfirmUninstall(string text, string title) =>
        M14Native.ShowMessageUtf8(text, title, M14Native.MessageModeYesNoWarning) == DialogResultYes;

    internal static void ShowUninstallResult(string text, string title, bool hasErrors) =>
        _ = M14Native.ShowMessageUtf8(
            text,
            title,
            hasErrors ? M14Native.MessageModeOkWarning : M14Native.MessageModeOkInfo);
}
