using System.IO;
using System.Xml.Linq;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class SettingsSearchMatcherTests
{
    [Theory]
    [InlineData("Ẩn notch khi không hoạt động", "an notch khi khong hoat dong")]
    [InlineData("GPU refraction (experimental)", "gpu-refraction")]
    [InlineData("Show Spotify Canvas background", "spotify canvas")]
    [InlineData("निष्क्रिय होने पर अपने आप छिपाएँ", "निष्क्रिय छिपाएँ")]
    [InlineData("スマートサムネイルクロップ", "サムネイル")]
    public void IsMatchSupportsSupportedScriptsAndPunctuation(string source, string query)
    {
        Assert.True(SettingsSearchMatcher.IsMatch(source, query));
    }

    [Fact]
    public void NormalizeMakesVietnameseDStrokeAccentInsensitive()
    {
        Assert.Equal(
            "tu dong an khi khong hoat dong",
            SettingsSearchMatcher.Normalize("Tự động ẩn khi không hoạt động"));
    }

    [Fact]
    public void IsMatchAllowsNonAdjacentQueryWordsInAnyOrder()
    {
        const string source = "Show the blurred album-art glow behind the expanded media view";

        Assert.True(SettingsSearchMatcher.IsMatch(source, "media album"));
        Assert.True(SettingsSearchMatcher.IsMatch(source, "album blur"));
    }

    [Fact]
    public void IsMatchRequiresEveryQueryWord()
    {
        Assert.False(SettingsSearchMatcher.IsMatch(
            "Show the blurred album-art glow",
            "album battery"));
    }

    [Fact]
    public void IsMatchKeepsFuzzyMatchingForLongKeywords()
    {
        Assert.True(SettingsSearchMatcher.IsMatch(
            "Adjust the Canvas brightness",
            "canvas brightnes"));
    }

    [Fact]
    public void NativeLocaleOverlayAndReverseLookupPreserveKeyAndLanguageOrder()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-locale-overlay-{Guid.NewGuid():N}");
        string dirA = Path.Combine(tempRoot, "a");
        string dirB = Path.Combine(tempRoot, "b");
        string dirMalformed = Path.Combine(tempRoot, "malformed");
        Directory.CreateDirectory(dirA);
        Directory.CreateDirectory(dirB);
        Directory.CreateDirectory(dirMalformed);
        try
        {
            File.WriteAllText(
                Path.Combine(dirA, "en.json"),
                """{"_metadata":{"name":"English","culture":"en-US"},"test.overlay.z":"SameTokenM02","test.overlay.a":"SAMETOKENM02","test.dedup.z":"IsoSameM02","test.dedup.a":"ISOSAMEM02","test.overlay.blank":"","_meta":"ignored"}""");
            File.WriteAllText(
                Path.Combine(dirB, "en.json"),
                """{"_metadata":{"name":"English","culture":"en-US"},"test.overlay.z":"   ","test.overlay.a":"a_val"}""");
            File.WriteAllText(
                Path.Combine(dirB, "vi.json"),
                """{"_metadata":{"name":"Tiếng Việt","culture":"vi-VN"},"test.overlay.a":"first","test.overlay.z":"last","test.dedup.a":"first","test.dedup.z":"last"}""");
            File.WriteAllText(
                Path.Combine(dirMalformed, "en.json"),
                """{"test.overlay.a":"broken","z":}""");

            using var locale = LocaleSafeHandle.Create([dirA, dirB]);
            locale.DiscoverDirectory(dirMalformed);

            Assert.Equal("SameTokenM02", locale.Get("test.overlay.z"));
            Assert.Equal(string.Empty, locale.Get("test.overlay.blank"));
            Assert.Equal("_meta", locale.Get("_meta"));
            Assert.Equal("a_val", locale.Get("test.overlay.a"));

            Assert.Equal(["ISOSAMEM02", "first", "last"], locale.FindTranslations("isosamem02"));
            Assert.Equal(["SameTokenM02", "last"], locale.FindTranslations("sametokenm02"));
            Assert.Equal(["unmatched-m02-token"], locale.FindTranslations("unmatched-m02-token"));
        }
        finally
        {
            try { Directory.Delete(tempRoot, recursive: true); } catch { }
        }
    }

    [Fact]
    public void TranslationLookupIncludesNewlySupportedHindi()
    {
        var translations = Loc.GetAllTranslations("Width");

        Assert.Contains("Chiều rộng", translations);
        Assert.Contains("幅", translations);
        Assert.Contains("चौड़ाई", translations);
    }

    [Fact]
    public void TranslationLookupWorksFromAnySupportedLanguage()
    {
        var translations = Loc.GetAllTranslations("चौड़ाई");

        Assert.Contains("Width", translations);
        Assert.Contains("Chiều rộng", translations);
    }

    [Fact]
    public void EverySettingsSectionContributesAtLeastOneSearchResult()
    {
        string repositoryRoot = FindRepositoryRoot();
        var document = XDocument.Load(Path.Combine(repositoryRoot, "Windows", "SettingsWindow.xaml"));
        XNamespace presentation = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
        XNamespace xaml = "http://schemas.microsoft.com/winfx/2006/xaml";
        string[] panelNames =
        {
            "PanelAppearance", "PanelBehavior", "PanelSkins", "PanelDevices", "PanelSystem", "PanelPrivacy", "PanelSpotlight",
            "PanelFileTray", "PanelAdvanced", "PanelPerformance", "PanelDonating", "PanelUpdates"
        };

        foreach (string panelName in panelNames)
        {
            XElement? panel = document.Descendants(presentation + "StackPanel")
                .SingleOrDefault(element => (string?)element.Attribute(xaml + "Name") == panelName);
            Assert.NotNull(panel);
            Assert.Contains(panel.Descendants(presentation + "Border"), border =>
                (string?)border.Attribute("Style") == "{StaticResource SettingRowBorder}"
                && border.Parent?.Name == presentation + "StackPanel");
        }
    }

    [Fact]
    public void PrivacySectionLivesInItsOwnSettingsSection()
    {
        string repositoryRoot = FindRepositoryRoot();
        var document = XDocument.Load(Path.Combine(repositoryRoot, "Windows", "SettingsWindow.xaml"));
        XNamespace presentation = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
        XNamespace xaml = "http://schemas.microsoft.com/winfx/2006/xaml";

        XElement? privacyNav = document.Descendants(presentation + "Border")
            .SingleOrDefault(element => (string?)element.Attribute(xaml + "Name") == "NavPrivacy");
        Assert.NotNull(privacyNav);
        Assert.Equal("Privacy", (string?)privacyNav.Attribute("Tag"));

        XElement? privacyPanel = document.Descendants(presentation + "StackPanel")
            .SingleOrDefault(element => (string?)element.Attribute(xaml + "Name") == "PanelPrivacy");
        Assert.NotNull(privacyPanel);
    }

    [Fact]
    public void SpotlightToggleLivesInItsOwnSettingsSection()
    {
        string repositoryRoot = FindRepositoryRoot();
        var document = XDocument.Load(Path.Combine(repositoryRoot, "Windows", "SettingsWindow.xaml"));
        XNamespace presentation = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
        XNamespace xaml = "http://schemas.microsoft.com/winfx/2006/xaml";

        XElement? spotlightNav = document.Descendants(presentation + "Border")
            .SingleOrDefault(element => (string?)element.Attribute(xaml + "Name") == "NavSpotlight");
        Assert.NotNull(spotlightNav);
        Assert.Equal("Spotlight", (string?)spotlightNav.Attribute("Tag"));

        XElement? spotlightPanel = document.Descendants(presentation + "StackPanel")
            .SingleOrDefault(element => (string?)element.Attribute(xaml + "Name") == "PanelSpotlight");
        XElement? systemPanel = document.Descendants(presentation + "StackPanel")
            .SingleOrDefault(element => (string?)element.Attribute(xaml + "Name") == "PanelSystem");
        Assert.NotNull(spotlightPanel);
        Assert.NotNull(systemPanel);

        Assert.Contains(spotlightPanel.Descendants(presentation + "CheckBox"),
            element => (string?)element.Attribute(xaml + "Name") == "EnableSpotlightCheck");
        Assert.DoesNotContain(systemPanel.Descendants(presentation + "CheckBox"),
            element => (string?)element.Attribute(xaml + "Name") == "EnableSpotlightCheck");
    }

    [Fact]
    public void SmartSearchSupportsShortPrefixCompoundAcronymAndSynonymQueries()
    {
        Assert.True(SettingsSearchMatcher.IsMatch("Automatically hide notch when idle", "a"));
        Assert.True(SettingsSearchMatcher.IsMatch("Audio mixer and equalizer", "au"));
        Assert.True(SettingsSearchMatcher.IsMatch("Hide notch in fullscreen apps", "screen"));
        Assert.True(SettingsSearchMatcher.IsMatch("Show Spotify Canvas background", "sc"));
        Assert.True(SettingsSearchMatcher.IsMatch("Press Alt + Space to launch Spotlight", "hotkey"));

        int titleMatch = SettingsSearchMatcher.GetRowMatchScore("width", "width notch horizontal size", "appearance width notch horizontal size", "width");
        int descMatch = SettingsSearchMatcher.GetRowMatchScore("corner radius", "adjust corner radius for width", "appearance adjust corner radius for width", "width");
        Assert.True(titleMatch > descMatch);
    }

    [Theory]
    [InlineData("Microphone", "Microphone input", "Privacy microphone input", "camera", false)]
    [InlineData("Height", "Adjust height", "Appearance adjust height", "appearance width", false)]
    [InlineData("Weather", "Show current weather", "System show current weather", "sc", false)]
    [InlineData("Mapping", "Configure mapping", "Behavior configure mapping", "pin", false)]
    [InlineData("Opacity", "Adjust transparency", "Appearance adjust transparency", "transparency", true)]
    [InlineData("Liquid Glass Blur", "Adjust blur", "Appearance adjust blur", "lgb", true)]
    public void RowSearchUsesPreciseKeywordsAndAliases(string title, string content, string combined, string query, bool expected)
    {
        int score = SettingsSearchMatcher.GetRowMatchScore(
            SettingsSearchMatcher.Normalize(title),
            SettingsSearchMatcher.Normalize(content),
            SettingsSearchMatcher.Normalize(combined),
            SettingsSearchMatcher.Normalize(query));

        Assert.Equal(expected, score > 0);
    }

    [Theory]
    [InlineData("opacity", "adjust transparency", "appearance adjust transparency", "appearance opactiy", true, true)]
    [InlineData("opacity", "adjust transparency", "appearance adjust transparency", "appearance opactiy", false, false)]
    [InlineData("opacity", "adjust transparency", "appearance adjust transparency", "appearnace opactiy", true, false)]
    [InlineData("width", "horizontal size", "appearance horizontal size", "appearance horizontal width", false, true)]
    [InlineData("width", "horizontal size", "", "width horizontal", false, true)]
    public void RowSearchCombinesFieldsWithoutDroppingQueryWords(
        string title, string content, string combined, string query, bool allowFuzzy, bool expected)
    {
        int score = SettingsSearchMatcher.GetRowMatchScore(title, content, combined, query, allowFuzzy);

        Assert.Equal(expected, score > 0);
    }

    [Fact]
    public void ExactSettingNameOutranksPrefixWithMoreDescriptionMatches()
    {
        int exact = SettingsSearchMatcher.GetRowMatchScore("clock", "choose a style", "appearance choose a style", "clock");
        int prefix = SettingsSearchMatcher.GetRowMatchScore("clockwise animation", "clockwise motion", "appearance clockwise motion", "clock");

        Assert.True(exact > prefix);
    }

    private static string FindRepositoryRoot()
    {
        var directory = new DirectoryInfo(AppContext.BaseDirectory);
        while (directory != null)
        {
            if (File.Exists(Path.Combine(directory.FullName, "V-Notch.csproj")))
            {
                return directory.FullName;
            }

            directory = directory.Parent;
        }

        throw new DirectoryNotFoundException("Could not locate the V-Notch repository root.");
    }
}
