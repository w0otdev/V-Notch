using System.IO;
using System.Windows.Media;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal static class SpotlightSolidIcons
{
    private static Geometry Freeze(string data, int viewport = 24)
    {
        // Parsed geometries can be frozen; scaling needs a writable copy.
        var geometry = Geometry.Parse(data).Clone();
        if (viewport != 24) geometry.Transform = new ScaleTransform(24.0 / viewport, 24.0 / viewport);
        geometry.Freeze();
        return geometry;
    }

    private static readonly Geometry Settings = Freeze("M18.929 9.130 L21.848 10.264 L21.848 13.736 L18.929 14.870 L18.929 14.870 L20.192 17.736 L17.736 20.192 L14.870 18.929 L14.870 18.929 L13.736 21.848 L10.264 21.848 L9.130 18.929 L9.130 18.929 L6.264 20.192 L3.808 17.736 L5.071 14.870 L5.071 14.870 L2.152 13.736 L2.152 10.264 L5.071 9.130 L5.071 9.130 L3.808 6.264 L6.264 3.808 L9.130 5.071 L9.130 5.071 L10.264 2.152 L13.736 2.152 L14.870 5.071 L14.870 5.071 L17.736 3.808 L20.192 6.264 L18.929 9.130 Z M12 8 A4 4 0 1 0 12 16 A4 4 0 1 0 12 8 Z");
    private static readonly Geometry Restart = Freeze("M4 4 L4 9 L9 9 L7.2 7.2 A7 7 0 1 1 5 12 L2 12 A10 10 0 1 0 5.1 5.1 Z");
    private static readonly Geometry Power = Freeze("M10.5 2 L13.5 2 L13.5 12 L10.5 12 Z M6 4 L8 6.5 A7 7 0 1 0 16 6.5 L18 4 A10 10 0 1 1 6 4 Z");
    private static readonly Geometry Lock = Freeze("M7 10 L7 7 A5 5 0 0 1 17 7 L17 10 L19 10 Q20 10 20 11 L20 21 Q20 22 19 22 L5 22 Q4 22 4 21 L4 11 Q4 10 5 10 Z M10 10 L14 10 L14 7 A2 2 0 0 0 10 7 Z M11 14 L11 18 L13 18 L13 14 Z");
    private static readonly Geometry SignOut = Freeze("M3 2 L12 2 L12 5 L6 5 L6 19 L12 19 L12 22 L3 22 Z M15 6 L22 12 L15 18 L15 14 L9 14 L9 10 L15 10 Z");
    private static readonly Geometry Moon = Freeze("M14 2 A10 10 0 1 0 22 16 A9 9 0 0 1 14 2 Z");
    private static readonly Geometry Trash = Freeze("M8 2 L16 2 L17 5 L21 5 L21 8 L3 8 L3 5 L7 5 Z M5 10 L19 10 L18 21 Q18 22 16 22 L8 22 Q6 22 6 21 Z");

    // Phosphor Icons (MIT), pinned sources and attribution in docs/THIRD_PARTY_NOTICES.md.
    private static readonly Geometry File = Freeze("F1 M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34ZM152,88V44l44,44Z", 256);
    private static readonly Geometry CodeFile = Freeze("F1 M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34Zm-104,88a8,8,0,0,1-11.32,11.32l-24-24a8,8,0,0,1,0-11.32l24-24a8,8,0,0,1,11.32,11.32L91.31,152Zm72-12.68-24,24a8,8,0,0,1-11.32-11.32L164.69,152l-18.35-18.34a8,8,0,0,1,11.32-11.32l24,24A8,8,0,0,1,181.66,157.66ZM152,88V44l44,44Z", 256);
    private static readonly Geometry TextFile = Freeze("F1 M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34ZM160,176H96a8,8,0,0,1,0-16h64a8,8,0,0,1,0,16Zm0-32H96a8,8,0,0,1,0-16h64a8,8,0,0,1,0,16Zm-8-56V44l44,44Z", 256);
    private static readonly Geometry ArchiveFile = Freeze("F1 M184,144H168a8,8,0,0,0-8,8v55.73a8.17,8.17,0,0,0,7.47,8.25,8,8,0,0,0,8.53-8v-8h7.4c15.24,0,28.14-11.92,28.59-27.15A28,28,0,0,0,184,144Zm-.35,40H176V160h8A12,12,0,0,1,196,173.16,12.25,12.25,0,0,1,183.65,184ZM136,152v55.73a8.17,8.17,0,0,1-7.47,8.25,8,8,0,0,1-8.53-8V152.27a8.17,8.17,0,0,1,7.47-8.25A8,8,0,0,1,136,152ZM96,208.53A8.17,8.17,0,0,1,87.73,216H56.23a8.27,8.27,0,0,1-6-2.5A8,8,0,0,1,49.05,204l25.16-44H56.27A8.17,8.17,0,0,1,48,152.53,8,8,0,0,1,56,144H87.77a8.27,8.27,0,0,1,6,2.5A8,8,0,0,1,95,156L69.79,200H88A8,8,0,0,1,96,208.53ZM213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40v76a4,4,0,0,0,4,4H212a4,4,0,0,0,4-4V88A8,8,0,0,0,213.66,82.34ZM152,88V44l44,44Z", 256);
    private static readonly Geometry PdfFile = Freeze("F1 M44,120H212a4,4,0,0,0,4-4V88a8,8,0,0,0-2.34-5.66l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40v76A4,4,0,0,0,44,120ZM152,44l44,44H152Zm72,108.53a8.18,8.18,0,0,1-8.25,7.47H192v16h15.73a8.17,8.17,0,0,1,8.25,7.47,8,8,0,0,1-8,8.53H192v15.73a8.17,8.17,0,0,1-7.47,8.25,8,8,0,0,1-8.53-8V152a8,8,0,0,1,8-8h32A8,8,0,0,1,224,152.53ZM64,144H48a8,8,0,0,0-8,8v55.73A8.17,8.17,0,0,0,47.47,216,8,8,0,0,0,56,208v-8h7.4c15.24,0,28.14-11.92,28.59-27.15A28,28,0,0,0,64,144Zm-.35,40H56V160h8a12,12,0,0,1,12,13.16A12.25,12.25,0,0,1,63.65,184ZM128,144H112a8,8,0,0,0-8,8v56a8,8,0,0,0,8,8h15.32c19.66,0,36.21-15.48,36.67-35.13A36,36,0,0,0,128,144Zm-.49,56H120V160h8a20,20,0,0,1,20,20.77C147.58,191.59,138.34,200,127.51,200Z", 256);
    private static readonly Geometry ImageFile = Freeze("F1 M158.66,219.56A8,8,0,0,1,152,232H24a8,8,0,0,1-6.73-12.33l36-56a8,8,0,0,1,13.46,0l9.76,15.18,20.85-31.29a8,8,0,0,1,13.32,0ZM216,88V216a16,16,0,0,1-16,16h-8a8,8,0,0,1,0-16h8V96H152a8,8,0,0,1-8-8V40H56v88a8,8,0,0,1-16,0V40A16,16,0,0,1,56,24h96a8,8,0,0,1,5.66,2.34l56,56A8,8,0,0,1,216,88Zm-56-8h28.69L160,51.31Z", 256);
    private static readonly Geometry AudioFile = Freeze("F1 M152,180a40.55,40.55,0,0,1-20,34.91A8,8,0,0,1,124,201.09a24.49,24.49,0,0,0,0-42.18A8,8,0,0,1,132,145.09,40.55,40.55,0,0,1,152,180ZM99.06,128.61a8,8,0,0,0-8.72,1.73L68.69,152H48a8,8,0,0,0-8,8v40a8,8,0,0,0,8,8H68.69l21.65,21.66A8,8,0,0,0,104,224V136A8,8,0,0,0,99.06,128.61ZM216,88V216a16,16,0,0,1-16,16H168a8,8,0,0,1,0-16h32V96H152a8,8,0,0,1-8-8V40H56v80a8,8,0,0,1-16,0V40A16,16,0,0,1,56,24h96a8,8,0,0,1,5.66,2.34l56,56A8,8,0,0,1,216,88Zm-56-8h28.69L160,51.31Z", 256);
    private static readonly Geometry VideoFile = Freeze("F1 M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40v72a8,8,0,0,0,16,0V40h88V88a8,8,0,0,0,8,8h48V216h-8a8,8,0,0,0,0,16h8a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34ZM160,51.31,188.69,80H160ZM155.88,145a8,8,0,0,0-8.12.22l-19.95,12.46A16,16,0,0,0,112,144H48a16,16,0,0,0-16,16v48a16,16,0,0,0,16,16h64a16,16,0,0,0,15.81-13.68l19.95,12.46A8,8,0,0,0,160,216V152A8,8,0,0,0,155.88,145ZM144,201.57l-16-10V176.43l16-10Z", 256);
    private static readonly Geometry Folder = Freeze("F1 M216,72H131.31L104,44.69A15.88,15.88,0,0,0,92.69,40H40A16,16,0,0,0,24,56V200.62A15.41,15.41,0,0,0,39.39,216h177.5A15.13,15.13,0,0,0,232,200.89V88A16,16,0,0,0,216,72ZM40,56H92.69l16,16H40Z", 256);
    private static readonly Geometry Application = Freeze("F1 M216,40H40A16,16,0,0,0,24,56V200a16,16,0,0,0,16,16H216a16,16,0,0,0,16-16V56A16,16,0,0,0,216,40ZM68,96A12,12,0,1,1,80,84,12,12,0,0,1,68,96Zm40,0a12,12,0,1,1,12-12A12,12,0,0,1,108,96Z", 256);
    private static readonly Geometry Calculator = Freeze("F1 M200,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V40A16,16,0,0,0,200,24ZM88,200a12,12,0,1,1,12-12A12,12,0,0,1,88,200Zm0-40a12,12,0,1,1,12-12A12,12,0,0,1,88,160Zm40,40a12,12,0,1,1,12-12A12,12,0,0,1,128,200Zm0-40a12,12,0,1,1,12-12A12,12,0,0,1,128,160Zm40,40a12,12,0,1,1,12-12A12,12,0,0,1,168,200Zm0-40a12,12,0,1,1,12-12A12,12,0,0,1,168,160Zm16-56a8,8,0,0,1-8,8H80a8,8,0,0,1-8-8V64a8,8,0,0,1,8-8h96a8,8,0,0,1,8,8Z", 256);

    internal static Geometry? Get(SpotlightSearchItem item) => item.Kind switch
    {
        SpotlightResultKind.File => GetFileIcon(item.Target),
        SpotlightResultKind.Folder => Folder,
        SpotlightResultKind.Application => Application,
        SpotlightResultKind.Calculation => Calculator,
        SpotlightResultKind.Settings => Settings,
        SpotlightResultKind.SystemAction => SpotlightSystemCatalog.Find(item.Target)?.Key switch
        {
            "restart" or "advancedRestart" => Restart,
            "shutdown" => Power,
            "lock" => Lock,
            "signOut" => SignOut,
            "hibernate" => Moon,
            "recycleBin" => Trash,
            _ => null
        },
        _ => null
    };

    internal static bool PreferFileTypeIcon(string target)
    {
        var icon = GetFileIcon(target);
        // Keep shell thumbnails and application icons; documents get a stable
        // file-type symbol even when Windows supplies its generic blank page.
        return icon != ImageFile && icon != AudioFile && icon != VideoFile && icon != Application;
    }

    private static Geometry GetFileIcon(string target) => Path.GetExtension(target).ToLowerInvariant() switch
    {
        ".rs" or ".cs" or ".csx" or ".cpp" or ".c" or ".h" or ".hpp" or ".swift" or ".go"
            or ".py" or ".rb" or ".java" or ".kt" or ".js" or ".jsx" or ".ts" or ".tsx"
            or ".html" or ".css" or ".scss" or ".xaml" or ".xml" or ".json" or ".toml"
            or ".yaml" or ".yml" or ".sh" or ".ps1" or ".bat" or ".cmd" or ".sql" => CodeFile,
        ".txt" or ".md" or ".log" or ".rtf" or ".doc" or ".docx" or ".odt" or ".csv"
            or ".xls" or ".xlsx" or ".ppt" or ".pptx" => TextFile,
        ".zip" or ".7z" or ".rar" or ".tar" or ".gz" or ".bz2" or ".xz" => ArchiveFile,
        ".pdf" => PdfFile,
        ".png" or ".jpg" or ".jpeg" or ".gif" or ".webp" or ".bmp" or ".ico" or ".svg"
            or ".tif" or ".tiff" or ".heic" or ".avif" => ImageFile,
        ".mp3" or ".wav" or ".flac" or ".aac" or ".m4a" or ".ogg" or ".wma" => AudioFile,
        ".mp4" or ".mkv" or ".mov" or ".avi" or ".webm" or ".wmv" or ".m4v" => VideoFile,
        ".exe" or ".lnk" or ".cpl" or ".msc" or ".appref-ms" => Application,
        _ => File
    };
}
