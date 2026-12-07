using System;
using System.Collections.Concurrent;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using CommunityToolkit.Mvvm.ComponentModel;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;

namespace VNotch.ViewModels;

public sealed partial class ClipboardCardViewModel : ObservableObject
{
    private static readonly FontFamily SharedContentFont = AppFonts.Get();
    private static readonly Brush SharedCardBrush = CreateFrozenSurfaceGradient();
    private static readonly ConcurrentDictionary<uint, Brush> ArgbBrushCache = new();

    private M08Postcard.CardPresentation? _presentation;
    private Brush? _cardBrush;
    private bool? _isMasked;
    private string _age = string.Empty;
    private int _ageBucket = -1;
    private int _ageValue = -1;
    private string? _fileTypeTag;
    private string? _size;
    private Size? _maskedPreviewSize;
    private Size? _estimatedMaskedPreviewSize;
    private bool _isRevealed;
    private string? _revealedText;
    private int _revealVersion;
    private int _copyVersion;

    [ObservableProperty] private ImageSource? _image;

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(DisplaySourceIcon))]
    private ImageSource? _sourceIcon;

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(FilePreviewIcon))]
    private ImageSource? _fileIcon;

    [ObservableProperty] private bool _isCopied;
    [ObservableProperty] private bool _isMenuOpen;

    public ClipboardCardViewModel(ClipboardEntry entry)
        : this(entry, null, null)
    {
    }

    internal ClipboardCardViewModel(ClipboardEntry entry, bool? isMasked)
        : this(entry, isMasked, null)
    {
    }

    internal ClipboardCardViewModel(ClipboardEntry entry, M08Postcard.CardPresentation presentation)
        : this(entry, entry.IsSensitive, presentation)
    {
    }

    private ClipboardCardViewModel(ClipboardEntry entry, bool? isMasked, M08Postcard.CardPresentation? presentation)
    {
        Entry = entry;
        _isMasked = isMasked;
        _presentation = presentation;
        _estimatedMaskedPreviewSize = EstimateMaskedPreviewSize(entry, isMasked ?? entry.IsSensitive);
        if (presentation.HasValue)
        {
            ApplyAgeFromValues(presentation.Value.AgeBucket, presentation.Value.AgeValue);
        }
    }

    internal int SlotIndex { get; set; } = -1;
    internal (int Width, int Height) PreviewTarget { get; set; }
    public ClipboardEntry Entry { get; private set; }
    public ClipboardKind Kind => Entry.Kind;
    public bool IsPinned => Entry.IsPinned;

    public bool IsRevealed
    {
        get => _isRevealed;
        set
        {
            if (!SetProperty(ref _isRevealed, value)) return;
            OnPropertyChanged(nameof(MaskedPreviewWidth));
            OnPropertyChanged(nameof(MaskedPreviewHeight));
            OnPropertyChanged(nameof(Preview));
            OnPropertyChanged(nameof(Title));
            OnPropertyChanged(nameof(DisplayPreview));
            OnPropertyChanged(nameof(BlurRadius));
            OnPropertyChanged(nameof(MaskedTextOpacity));
            OnPropertyChanged(nameof(RevealIconKind));
            OnPropertyChanged(nameof(RevealTooltip));
        }
    }

    public double BlurRadius => IsMasked && !IsRevealed ? 12.0 : 0.0;
    public double MaskedTextOpacity => IsMasked && !IsRevealed ? 0.0 : 1.0;
    public bool IsMasked => _isMasked ??= Entry.IsSensitive;

    public string Preview
    {
        get
        {
            if (IsMasked && !IsRevealed) return M08Native.SensitiveMask;
            if (!string.IsNullOrEmpty(_revealedText)) return _revealedText;
            return Entry.Kind == ClipboardKind.Image ? string.Empty : Entry.Preview;
        }
    }

    public string DisplayPreview => Preview;
    internal bool NeedsMaskedPreviewSize => IsMasked && _maskedPreviewSize == null && Entry.Kind is not (ClipboardKind.File or ClipboardKind.Image);
    public double MaskedPreviewWidth => IsMasked && !IsRevealed ? (_maskedPreviewSize ?? _estimatedMaskedPreviewSize)?.Width ?? double.NaN : double.NaN;
    public double MaskedPreviewHeight => IsMasked && !IsRevealed ? (_maskedPreviewSize ?? _estimatedMaskedPreviewSize)?.Height ?? double.NaN : double.NaN;
    public Visibility MaskActionVisibility => IsMasked ? Visibility.Visible : Visibility.Collapsed;
    public TrayIconKind RevealIconKind => IsRevealed ? TrayIconKind.Lock : TrayIconKind.Unlock;
    public string RevealTooltip => IsRevealed ? Loc.Get("clipboard.hidePassword") : Loc.Get("clipboard.revealPassword");

    public string Title
    {
        get
        {
            if (IsMasked && !IsRevealed) return M08Native.SensitiveMask;
            if (Entry.Kind == ClipboardKind.Image && Entry.Title is "Image" or "Screenshot")
            {
                return Loc.Get(Entry.Title == "Image" ? "clipboard.image" : "clipboard.screenshot");
            }
            return !string.IsNullOrEmpty(_revealedText) ? _revealedText : Entry.Title;
        }
    }

    public string Source => string.IsNullOrEmpty(Entry.SourceApp) ? Loc.Get("clipboard.source") : Entry.SourceApp;
    public string FooterSource => Entry.IsPersonal ? Loc.Get("clipboard.category.personal") : Source;
    internal ImageSource? PreferredSourceIcon => TrayAppIcons.FindSource(Entry.SourceApp, Entry.SourceExecutable);
    internal ImageSource? PreferredFileIcon => TrayAppIcons.FindFile(FileExtension);
    public ImageSource DisplaySourceIcon => PreferredSourceIcon ?? SourceIcon ?? TrayAppIcons.ForContent(Entry.Kind);
    public ImageSource FilePreviewIcon => PreferredFileIcon ?? FileIcon ?? TrayAppIcons.Get(TrayAppIconKind.Document);
    public string Size => _size ??= FormatSize(Entry.ByteSize, Presentation.SizeUnit);
    public string FileExtension => Presentation.FileExtension;
    public string FileTypeTag => _fileTypeTag ??= Entry.FileCount > 1
        ? Loc.Get("clipboard.fileCount", Entry.FileCount)
        : Presentation.FileTypeTag;

    public Brush FileAccentBrush => GetCachedArgbBrush(Presentation.AccentArgb);
    public Brush FileBadgeBackgroundBrush => GetCachedArgbBrush(Presentation.BadgeArgb);
    public string Glyph => char.ConvertFromUtf32(Presentation.GlyphUtf16);
    public TrayIconKind IconKind => (TrayIconKind)Presentation.IconKind;

    public string Age
    {
        get
        {
            if (_age.Length == 0) RefreshAge(DateTime.UtcNow);
            return _age;
        }
    }

#pragma warning disable S2325
    public string MoreLabel => Loc.Get("clipboard.more");
    public string DetailsLabel => Loc.Get("clipboard.details");
    public string PinLabel => Loc.Get(Entry.IsPinned ? "clipboard.unpin" : "clipboard.pin");
    public string GroupsLabel => Loc.Get("clipboard.groups");
    public string PersonalLabel => Loc.Get(Entry.IsPersonal ? "clipboard.moveOut" : "clipboard.movePersonal");
    public string ArchiveLabel => Loc.Get(Entry.IsArchived ? "clipboard.unarchive" : "clipboard.archive");
    public string DeleteLabel => Loc.Get("clipboard.delete");
    public string CopiedLabel => Loc.Get("clipboard.copied");
#pragma warning restore S2325

    public FontFamily ContentFont => SharedContentFont;
    public Brush CardBrush => _cardBrush ??= CreateCardBrush(Entry, IsMasked);

    private M08Postcard.CardPresentation Presentation => _presentation ??= M08Native.EvalCardPresentation(
        (int)Entry.Kind, Entry.ByteSize, Entry.FileCount, Entry.PrimaryExtension, DateTime.UtcNow.Ticks, Entry.CopiedUtc.Ticks);

    public void UpdateEntry(ClipboardEntry entry) => UpdatePreparedEntry(entry, null, null);

    internal bool? GetCachedMasking(ClipboardEntry entry)
        => entry.IsSensitive == Entry.IsSensitive && entry.Preview == Entry.Preview
           && entry.SourceApp == Entry.SourceApp && entry.SourceExecutable == Entry.SourceExecutable
            ? _isMasked
            : null;

    internal void UpdatePreparedEntry(ClipboardEntry entry, bool? isMasked, M08Postcard.CardPresentation? presentation = null)
    {
        if (entry.Id != Entry.Id) throw new ArgumentException("Cannot change a card's identity.", nameof(entry));
        if (Entry == entry)
        {
            if (isMasked.HasValue) _isMasked = isMasked;
            if (presentation.HasValue) _presentation = presentation;
            return;
        }

        Hide();
        ReleaseMaskedPreviewSize();
        _isMasked = isMasked ?? GetCachedMasking(entry);
        _presentation = presentation;
        Entry = entry;
        _estimatedMaskedPreviewSize = EstimateMaskedPreviewSize(entry, IsMasked);
        _cardBrush = null;
        _fileTypeTag = null;
        _size = null;
        _ageBucket = -1;
        _ageValue = -1;
        if (presentation.HasValue) ApplyAgeFromValues(presentation.Value.AgeBucket, presentation.Value.AgeValue);
        else RefreshAge(DateTime.UtcNow);
        OnPropertyChanged(string.Empty);
    }

    internal int NextCopyVersion() => ++_copyVersion;
    internal bool IsCopyVersionCurrent(int version) => version == _copyVersion;

    internal async Task PrepareMaskedPreviewAsync(ClipboardHistoryStore store, CancellationToken cancellation)
    {
        if (!NeedsMaskedPreviewSize) return;
        int version = _revealVersion;
        var content = await store.GetContentAsync(Entry.Id);
        if (cancellation.IsCancellationRequested || version != _revealVersion || Entry.IsPersonal && !store.IsPersonalUnlocked) return;

        var text = new TextBlock
        {
            Text = content.Text,
            FontFamily = SharedContentFont,
            FontSize = 14,
            FontWeight = FontWeights.SemiBold,
            LineHeight = 19,
            LineStackingStrategy = LineStackingStrategy.BlockLineHeight,
            Padding = new Thickness(0, 2, 0, 2),
            TextWrapping = TextWrapping.Wrap,
            TextTrimming = TextTrimming.CharacterEllipsis,
            MaxHeight = 99
        };
        text.Measure(new Size(182, 99));
        _maskedPreviewSize = text.DesiredSize;
        _estimatedMaskedPreviewSize = null;
        text.Text = string.Empty;
        OnPropertyChanged(nameof(MaskedPreviewWidth));
        OnPropertyChanged(nameof(MaskedPreviewHeight));
    }

    internal void ReleaseMaskedPreviewSize()
    {
        if (_maskedPreviewSize == null && _estimatedMaskedPreviewSize == null) return;
        _maskedPreviewSize = null;
        _estimatedMaskedPreviewSize = null;
        OnPropertyChanged(nameof(MaskedPreviewWidth));
        OnPropertyChanged(nameof(MaskedPreviewHeight));
    }

    private static Size? EstimateMaskedPreviewSize(ClipboardEntry entry, bool isMasked)
    {
        if (!isMasked || entry.Kind is ClipboardKind.File or ClipboardKind.Image || entry.ByteSize <= 0)
            return null;

        double approxChars = Math.Clamp(entry.ByteSize, 6, 140);
        const double maxWidth = 182.0;
        const double avgCharWidth = 8.2;
        const double lineHeight = 19.0;
        const double verticalPadding = 4.0;
        const int charsPerLine = 22;

        if (approxChars <= charsPerLine)
        {
            return new Size(Math.Clamp(approxChars * avgCharWidth, 48.0, maxWidth), lineHeight + verticalPadding);
        }

        int lines = Math.Clamp((int)Math.Ceiling(approxChars / charsPerLine), 2, 5);
        return new Size(maxWidth, Math.Min(99.0, lines * lineHeight + verticalPadding));
    }

    public async Task RevealAsync(ClipboardHistoryStore store)
    {
        if (!IsMasked) return;
        int version = ++_revealVersion;
        if (string.IsNullOrEmpty(_revealedText))
        {
            var content = await store.GetContentAsync(Entry.Id);
            if (version != _revealVersion || Entry.IsPersonal && !store.IsPersonalUnlocked) return;
            string resolved = Entry.Kind == ClipboardKind.File || content.Text.Length == 0
                ? string.Join(Environment.NewLine, content.Files.Select(file => file.Name))
                : content.Text;
            if (!string.IsNullOrEmpty(resolved)) _revealedText = resolved;
        }
        IsRevealed = true;
    }

    public void Hide()
    {
        ++_revealVersion;
        _revealedText = null;
        IsRevealed = false;
    }

    internal void RefreshAge(DateTime nowUtc)
    {
        var (bucket, value) = M08Native.EvalAgeBucket(nowUtc.Ticks, Entry.CopiedUtc.Ticks);
        ApplyAgeFromValues(bucket, value);
    }

    public void ApplyLocalization()
    {
        _size = null;
        _fileTypeTag = null;
        _ageBucket = -1;
        _ageValue = -1;
        RefreshAge(DateTime.UtcNow);
        foreach (string property in new[]
        {
            nameof(MoreLabel), nameof(DetailsLabel), nameof(PinLabel), nameof(GroupsLabel),
            nameof(PersonalLabel), nameof(ArchiveLabel), nameof(DeleteLabel), nameof(CopiedLabel),
            nameof(Title), nameof(Source), nameof(FooterSource), nameof(Size), nameof(FileTypeTag)
        })
        {
            OnPropertyChanged(property);
        }
    }

    private void ApplyAgeFromValues(int bucket, int value)
    {
        if (bucket == _ageBucket && value == _ageValue && _age.Length != 0) return;
        _ageBucket = bucket;
        _ageValue = value;
        string label = bucket switch
        {
            0 => Loc.Get("clipboard.justNow"),
            1 => Loc.Get("clipboard.minutesAgo", value),
            2 => Loc.Get("clipboard.hoursAgo", value),
            _ => Loc.Get("clipboard.daysAgo", value)
        };
        if (_age.Length == 0) _age = label;
        else SetProperty(ref _age, label, nameof(Age));
    }

    private static string FormatSize(long bytes, byte sizeUnit)
    {
        return sizeUnit switch
        {
            0 => Loc.Get("clipboard.bytes", bytes),
            1 => (bytes / 1024d).ToString("0.#", Loc.GetCulture()) + " KB",
            _ => (bytes / (1024d * 1024)).ToString("0.#", Loc.GetCulture()) + " MB",
        };
    }

    private static Brush GetCachedArgbBrush(uint argb)
        => ArgbBrushCache.GetOrAdd(argb, static key =>
        {
            var color = Color.FromArgb((byte)(key >> 24), (byte)(key >> 16), (byte)(key >> 8), (byte)key);
            var brush = new SolidColorBrush(color);
            brush.Freeze();
            return brush;
        });

    private static Brush CreateCardBrush(ClipboardEntry entry, bool isMasked)
    {
        if (isMasked || entry.Kind != ClipboardKind.Color) return SharedCardBrush;
        return M08Native.TryParseColor(entry.Preview, out uint argb)
            ? GetCachedArgbBrush(argb)
            : SharedCardBrush;
    }

    private static LinearGradientBrush CreateFrozenSurfaceGradient()
    {
        var brush = new LinearGradientBrush(
            new GradientStopCollection
            {
                new(ClipboardTrayTokens.CardTop, 0.0),
                new(ClipboardTrayTokens.CardMiddle, 0.55),
                new(ClipboardTrayTokens.CardBottom, 1.0)
            },
            new Point(0, 0),
            new Point(0, 1));
        brush.Freeze();
        return brush;
    }
}
