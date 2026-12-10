using System;
using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Controls;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

public partial class WordClock : NumberFlowText
{
    private const string OClockLocKey = "wordClock.oclock";

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnWordClockFormatRequest
    {
        internal byte* LangUtf8;
        internal byte* PrefixUtf8;
        internal byte* OclockUtf8;
        internal uint LangLen;
        internal uint PrefixLen;
        internal uint OclockLen;
        internal int Hour24;
        internal int Minute;
        internal uint Pad0;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_word_clock_format_v2(
        in VnWordClockFormatRequest req,
        Span<byte> outUtf8,
        uint cap,
        out uint outLen);

    private readonly UiScheduledTimer _timer;
    private bool _isRunning;
    private int _lastRenderedMinuteKey = -1;
    private string _lastRenderedLanguage = "";

    public WordClock()
    {
        _timer = new UiScheduledTimer(DispatcherPriority.Normal)
        {
            Interval = ComputeNextMinuteDelay(DateTime.Now)
        };
        _timer.Tick += (_, _) => OnTimerTick();

        Loaded += (_, _) => UpdateRunningState();
        Unloaded += (_, _) => StopTimer();
        IsVisibleChanged += (_, _) => UpdateRunningState();
    }

    private void UpdateRunningState()
    {
        if (IsVisible && IsLoaded)
            StartTimer();
        else
            StopTimer();
    }

    private void StartTimer()
    {
        if (_isRunning) return;
        _isRunning = true;
        _lastRenderedMinuteKey = -1;
        UpdateText();
        ScheduleNextMinute();
    }

    private void StopTimer()
    {
        if (!_isRunning) return;
        _isRunning = false;
        _timer.Stop();
    }

    private void OnTimerTick()
    {
        if (!_isRunning) return;
        UpdateText();
        ScheduleNextMinute();
    }

    private void ScheduleNextMinute()
    {
        _timer.Stop();
        _timer.Interval = ComputeNextMinuteDelay(DateTime.Now);
        _timer.Start();
    }

    private static TimeSpan ComputeNextMinuteDelay(DateTime now)
    {
        int remainingMs = 60_000 - (now.Second * 1000 + now.Millisecond) + 15;
        return TimeSpan.FromMilliseconds(Math.Clamp(remainingMs, 25, 60_050));
    }

    private void UpdateText()
    {
        DateTime now = DateTime.Now;
        int minuteKey = now.Hour * 60 + now.Minute;
        if (minuteKey == _lastRenderedMinuteKey && _lastRenderedLanguage == Loc.CurrentLanguage) return;
        _lastRenderedMinuteKey = minuteKey;
        _lastRenderedLanguage = Loc.CurrentLanguage;

        Text = FormatLocalizedTime(now);
    }

    public void RefreshLocalization()
    {
        _lastRenderedMinuteKey = -1;
        UpdateText();
    }

    internal static string FormatLocalizedTime(DateTime now)
    {
        string lang = Loc.CurrentLanguage;
        string prefix = Loc.Get("wordClock.prefix");
        string oclock = now.Minute == 0 ? Loc.Get(OClockLocKey) : string.Empty;
        return FormatTime(lang, prefix, oclock, now.Hour, now.Minute);
    }

    internal static unsafe string FormatTime(string lang, string prefix, string oclock, int hour24, int minute)
    {
        const int stackLangBytes = 32;
        const int stackTextBytes = 128;
        const int stackOutBytes = 256;

        lang ??= string.Empty;
        prefix ??= string.Empty;
        oclock ??= string.Empty;

        int maxLang = Encoding.UTF8.GetMaxByteCount(lang.Length);
        int maxPrefix = Encoding.UTF8.GetMaxByteCount(prefix.Length);
        int maxOclock = Encoding.UTF8.GetMaxByteCount(oclock.Length);

        byte[]? rentedLang = maxLang > stackLangBytes ? ArrayPool<byte>.Shared.Rent(maxLang) : null;
        byte[]? rentedPrefix = maxPrefix > stackTextBytes ? ArrayPool<byte>.Shared.Rent(maxPrefix) : null;
        byte[]? rentedOclock = maxOclock > stackTextBytes ? ArrayPool<byte>.Shared.Rent(maxOclock) : null;

        Span<byte> langBuf = rentedLang is null ? stackalloc byte[stackLangBytes] : rentedLang;
        Span<byte> prefixBuf = rentedPrefix is null ? stackalloc byte[stackTextBytes] : rentedPrefix;
        Span<byte> oclockBuf = rentedOclock is null ? stackalloc byte[stackTextBytes] : rentedOclock;
        Span<byte> outBuf = stackalloc byte[stackOutBytes];

        try
        {
            int langLen = Encoding.UTF8.GetBytes(lang, langBuf);
            int prefixLen = Encoding.UTF8.GetBytes(prefix, prefixBuf);
            int oclockLen = Encoding.UTF8.GetBytes(oclock, oclockBuf);

            fixed (byte* pLang = langBuf, pPrefix = prefixBuf, pOclock = oclockBuf)
            {
                var req = new VnWordClockFormatRequest
                {
                    LangUtf8 = pLang,
                    PrefixUtf8 = pPrefix,
                    OclockUtf8 = pOclock,
                    LangLen = (uint)langLen,
                    PrefixLen = (uint)prefixLen,
                    OclockLen = (uint)oclockLen,
                    Hour24 = hour24,
                    Minute = minute
                };
                int rc = vn_word_clock_format_v2(in req, outBuf, (uint)outBuf.Length, out uint written);
                if (rc == (int)NativeStatus.Ok)
                    return Encoding.UTF8.GetString(outBuf[..(int)written]);
                if (rc != (int)NativeStatus.BufferTooSmall)
                    return string.Empty;

                byte[] rentedOut = ArrayPool<byte>.Shared.Rent((int)written);
                try
                {
                    rc = vn_word_clock_format_v2(in req, rentedOut, (uint)rentedOut.Length, out written);
                    return rc == (int)NativeStatus.Ok ? Encoding.UTF8.GetString(rentedOut, 0, (int)written) : string.Empty;
                }
                finally
                {
                    ArrayPool<byte>.Shared.Return(rentedOut);
                }
            }
        }
        finally
        {
            if (rentedLang is not null) ArrayPool<byte>.Shared.Return(rentedLang);
            if (rentedPrefix is not null) ArrayPool<byte>.Shared.Return(rentedPrefix);
            if (rentedOclock is not null) ArrayPool<byte>.Shared.Return(rentedOclock);
        }
    }
}
