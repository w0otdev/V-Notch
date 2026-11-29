using System;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public class YouTubeAndWeatherSecurityTests
{
    [Theory]
    [InlineData("http://127.0.0.1:9999/caption")]
    [InlineData("https://evil.com/youtube.com")]
    [InlineData("https://www.youtube.com:8443/api/timedtext")]
    [InlineData("https://user@www.youtube.com/api/timedtext")]
    [InlineData("https://notyoutube.com/api/timedtext")]
    public void CaptionTrack_RejectsUntrustedBaseUrls(string untrustedUrl)
    {
        var item = new YouTubeMetadataParsing.ParsedItem(untrustedUrl, "en", "English", ".en", "", 0, 0);
        var track = YouTubeSubtitleService.CreateCaptionTrack(item, null);

        Assert.False(YouTubeSubtitleService.IsAllowedCaptionBaseUrl(untrustedUrl));
        Assert.Null(track);
    }

    [Fact]
    public void CaptionTrack_AcceptsValidYouTubeTimedTextUrl()
    {
        const string validUrl = "https://www.youtube.com/api/timedtext?v=abc";
        var item = new YouTubeMetadataParsing.ParsedItem(validUrl, "en", "English", ".en", "", 0, 0);
        var track = YouTubeSubtitleService.CreateCaptionTrack(item, null);

        Assert.True(YouTubeSubtitleService.IsAllowedCaptionBaseUrl(validUrl));
        Assert.NotNull(track);
        Assert.Equal(validUrl, track!.BaseUrl);
        Assert.Equal("en", track.LanguageCode);
    }

    [Fact]
    public void ParseTimedTextXml_WithDtdDeclaration_RejectsCleanlyWithoutThrowing()
    {
        const string maliciousXml =
            "<!DOCTYPE foo [<!ENTITY xxe \"test\">]>" +
            "<transcript><text start=\"0\" dur=\"1\">&xxe;</text></transcript>";

        var lines = YouTubeSubtitleService.ParseCaptionResponse(System.Text.Encoding.UTF8.GetBytes(maliciousXml));

        Assert.NotNull(lines);
        Assert.Empty(lines);
    }
}
