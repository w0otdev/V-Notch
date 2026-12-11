using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Http.Headers;
using System.Net.Sockets;
using System.Text;

namespace VNotch.Services;

// WPF blocks Internet media on current runtimes. Serve the anonymous RAM buffer
// over loopback so playback does not require files or a global security opt-out.
internal sealed class CanvasMemoryStream : IDisposable
{
    private readonly byte[] _video;
    private readonly TcpListener _listener = new(IPAddress.Loopback, 0);
    private readonly CancellationTokenSource _stop = new();
    private int _disposed;

    internal Uri Source { get; }

    internal CanvasMemoryStream(byte[] video)
    {
        ArgumentNullException.ThrowIfNull(video);
        if (video.Length == 0) throw new ArgumentException("Canvas video is empty.", nameof(video));
        _video = video;
        _listener.Start(4);
        int port = ((IPEndPoint)_listener.LocalEndpoint).Port;
        Source = new Uri($"http://127.0.0.1:{port}/{Guid.NewGuid():N}.mp4");
        _ = ServeAsync(_stop.Token);
    }

    private async Task ServeAsync(CancellationToken cancellationToken)
    {
        var clients = new List<Task>(4);
        try
        {
            while (!cancellationToken.IsCancellationRequested)
            {
                clients.RemoveAll(task => task.IsCompleted);
                if (clients.Count >= 4)
                {
                    await Task.WhenAny(clients).ConfigureAwait(false);
                    continue;
                }
                var client = await _listener.AcceptTcpClientAsync(cancellationToken).ConfigureAwait(false);
                clients.Add(ServeConnectionAsync(client, cancellationToken));
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            return;
        }
        catch (SocketException) when (cancellationToken.IsCancellationRequested)
        {
            return;
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("CANVAS-STREAM", $"Local media stream failed: {ex.Message}");
        }
        finally
        {
            _listener.Stop();
            await Task.WhenAll(clients).ConfigureAwait(false);
        }
    }

    private async Task ServeConnectionAsync(TcpClient client, CancellationToken cancellationToken)
    {
        using (client)
        using (var requestTimeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken))
        {
            requestTimeout.CancelAfter(TimeSpan.FromSeconds(5));
            try
            {
                await ServeClientAsync(client.GetStream(), requestTimeout.Token).ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (requestTimeout.IsCancellationRequested)
            {
                return;
            }
            catch (IOException)
            {
                RuntimeLog.Debug("CANVAS-STREAM", "Local media player closed its request.");
            }
            catch (Exception ex)
            {
                RuntimeLog.Warn("CANVAS-STREAM", $"Local media request failed: {ex.Message}");
            }
        }
    }

    private async Task ServeClientAsync(NetworkStream stream, CancellationToken cancellationToken)
    {
        string? headers = await ReadHeadersAsync(stream, cancellationToken).ConfigureAwait(false);
        if (headers == null)
        {
            await WriteResponseAsync(stream, "400 Bad Request", 0, 0, null, false, cancellationToken).ConfigureAwait(false);
            return;
        }

        string[] lines = headers.Split("\r\n", StringSplitOptions.None);
        string[] request = lines[0].Split(' ');
        if (request.Length != 3 || request[1] != Source.AbsolutePath)
        {
            await WriteResponseAsync(stream, "404 Not Found", 0, 0, null, false, cancellationToken).ConfigureAwait(false);
            return;
        }
        bool head = request[0] == "HEAD";
        if (!head && request[0] != "GET")
        {
            await WriteResponseAsync(stream, "405 Method Not Allowed", 0, 0, null, false, cancellationToken).ConfigureAwait(false);
            return;
        }

        int start = 0;
        int length = _video.Length;
        string status = "200 OK";
        string? contentRange = null;
        string? range = lines.FirstOrDefault(line => line.StartsWith("Range:", StringComparison.OrdinalIgnoreCase));
        if (!head && range != null)
        {
            if (!TryGetRange(range[6..].Trim(), out start, out length))
            {
                await WriteResponseAsync(stream, "416 Range Not Satisfiable", 0, 0,
                    $"bytes */{_video.Length}", false, cancellationToken).ConfigureAwait(false);
                return;
            }
            status = "206 Partial Content";
            contentRange = $"bytes {start}-{start + length - 1}/{_video.Length}";
        }

        await WriteResponseAsync(stream, status, start, length, contentRange, !head, cancellationToken).ConfigureAwait(false);
    }

    private bool TryGetRange(string value, out int start, out int length)
    {
        start = length = 0;
        if (!RangeHeaderValue.TryParse(value, out var parsed) ||
            !string.Equals(parsed.Unit, "bytes", StringComparison.OrdinalIgnoreCase) || parsed.Ranges.Count != 1)
            return false;

        var range = parsed.Ranges.Single();
        long first = range.From ?? Math.Max(0, _video.LongLength - range.To.GetValueOrDefault());
        long last = range.From.HasValue ? Math.Min(range.To ?? (_video.LongLength - 1), _video.LongLength - 1) : _video.LongLength - 1;
        if (first < 0 || first > last || first >= _video.LongLength || (!range.From.HasValue && range.To <= 0))
            return false;

        start = (int)first;
        length = (int)(last - first + 1);
        return true;
    }

    private static async Task<string?> ReadHeadersAsync(NetworkStream stream, CancellationToken cancellationToken)
    {
        byte[] buffer = new byte[8192];
        int count = 0;
        while (count < buffer.Length)
        {
            int read = await stream.ReadAsync(buffer.AsMemory(count), cancellationToken).ConfigureAwait(false);
            if (read == 0) return null;
            count += read;
            int end = buffer.AsSpan(0, count).IndexOf("\r\n\r\n"u8);
            if (end >= 0) return Encoding.ASCII.GetString(buffer, 0, end);
        }
        return null;
    }

    private async Task WriteResponseAsync(NetworkStream stream, string status, int start, int length,
        string? contentRange, bool body, CancellationToken cancellationToken)
    {
        string headers = $"HTTP/1.1 {status}\r\nContent-Type: video/mp4\r\nContent-Length: {length.ToString(CultureInfo.InvariantCulture)}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n";
        if (contentRange != null) headers += $"Content-Range: {contentRange}\r\n";
        byte[] encoded = Encoding.ASCII.GetBytes(headers + "\r\n");
        await stream.WriteAsync(encoded, cancellationToken).ConfigureAwait(false);
        if (body && length > 0)
            await stream.WriteAsync(_video.AsMemory(start, length), cancellationToken).ConfigureAwait(false);
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        _stop.Cancel();
        _listener.Stop();
        _stop.Dispose();
    }
}
