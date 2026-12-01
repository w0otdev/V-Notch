using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class TranslationWrittenNumberTests
{
    [Fact]
    public void UnverifiedResultCanBeReadAndCopiedButNotReplaced() => SharedStaTestRunner.RunAsync(_ =>
    {
        var window = new TranslationWindow("vi", "en");
        try
        {
            window.ShowResult(new("There are two days a week.", "vi", "en", false));
            Assert.Equal("There are two days a week.", window.ResultText.Text);
            Assert.True(window.CopyButton.IsEnabled);
            Assert.False(window.ReplaceButton.IsEnabled);
            Assert.False(string.IsNullOrWhiteSpace(window.StatusText.Text));
        }
        finally
        {
            window.Close();
        }

        return Task.CompletedTask;
    });
}
