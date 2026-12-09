using System.Net.Http;

namespace VNotch.Tests;

// Existing bitmap fixtures inject encoded bytes; transport limits are tested against Rust separately.
internal static class ArtworkTestDownload
{
    internal static Func<string, CancellationToken, Task<byte[]>> FromClient(HttpClient client) => async (url, ct) =>
    {
        using var response = await client.GetAsync(url, ct);
        response.EnsureSuccessStatusCode();
        if (response.Content.Headers.ContentLength > 8 * 1024 * 1024)
            throw new HttpRequestException("Oversized fixture");
        byte[] bytes = await response.Content.ReadAsByteArrayAsync(ct);
        if (bytes.Length > 8 * 1024 * 1024) throw new HttpRequestException("Oversized fixture");
        return bytes;
    };
}
