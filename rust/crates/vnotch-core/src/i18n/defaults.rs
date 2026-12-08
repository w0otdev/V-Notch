//! Embedded baseline locale JSON payloads and built-in fallback key defaults.

use std::collections::HashMap;
use std::hash::BuildHasher;

/// Preferred display order of built-in V-Notch languages.
pub const DEFAULT_LANGUAGE_ORDER: &[&str] = &[
    "en", "vi", "zh", "pt", "ru", "ar", "ko", "es", "fr", "de", "ja", "hi", "it", "tr", "pl", "nl",
    "id",
];

// Embedded via include_bytes! from root Locales/*.json (tracked by scripts/r.ps1).
pub(crate) const EMBEDDED_LOCALES: &[(&str, &[u8])] = &[
    ("en", include_bytes!("../../../../../Locales/en.json")),
    ("vi", include_bytes!("../../../../../Locales/vi.json")),
    ("zh", include_bytes!("../../../../../Locales/zh.json")),
    ("pt", include_bytes!("../../../../../Locales/pt.json")),
    ("ru", include_bytes!("../../../../../Locales/ru.json")),
    ("ar", include_bytes!("../../../../../Locales/ar.json")),
    ("ko", include_bytes!("../../../../../Locales/ko.json")),
    ("es", include_bytes!("../../../../../Locales/es.json")),
    ("fr", include_bytes!("../../../../../Locales/fr.json")),
    ("de", include_bytes!("../../../../../Locales/de.json")),
    ("ja", include_bytes!("../../../../../Locales/ja.json")),
    ("hi", include_bytes!("../../../../../Locales/hi.json")),
    ("it", include_bytes!("../../../../../Locales/it.json")),
    ("tr", include_bytes!("../../../../../Locales/tr.json")),
    ("pl", include_bytes!("../../../../../Locales/pl.json")),
    ("nl", include_bytes!("../../../../../Locales/nl.json")),
    ("id", include_bytes!("../../../../../Locales/id.json")),
];

const DEFAULT_KEYS: [&str; 11] = [
    "common.new",
    "common.close",
    "setup.uninstall.invalidDir",
    "settings.translation.modelDownloadProgress",
    "update.preparingDownload",
    "media.nowPlaying",
    "media.noMedia",
    "media.unknownArtist",
    "nav.media",
    "nav.timer",
    "nav.audio",
];

const EN_DEFAULTS: [&str; 11] = [
    "NEW",
    "Close",
    "Invalid installation directory for uninstall.",
    "Model download progress",
    "Preparing download...",
    "Now Playing",
    "No media playing",
    "Unknown Artist",
    "Media",
    "Timer",
    "Audio",
];

const BUILT_IN_DEFAULTS: &[(&str, [&str; 11])] = &[
    (
        "vi",
        [
            "MỚI",
            "Đóng",
            "Thư mục cài đặt không hợp lệ để gỡ cài đặt.",
            "Tiến trình tải mô hình",
            "Đang chuẩn bị tải xuống...",
            "Đang phát",
            "Không có nhạc đang phát",
            "Nghệ sĩ không xác định",
            "Phương tiện",
            "Hẹn giờ",
            "Âm thanh",
        ],
    ),
    (
        "es",
        [
            "NUEVO",
            "Cerrar",
            "Directorio de instalación no válido para desinstalar.",
            "Progreso de descarga del modelo",
            "Preparando descarga...",
            "Reproduciendo ahora",
            "No hay multimedia en reproducción",
            "Artista desconocido",
            "Multimedia",
            "Temporizador",
            "Audio",
        ],
    ),
    (
        "fr",
        [
            "NOUVEAU",
            "Fermer",
            "Répertoire d'installation non valide pour la désinstallation.",
            "Progression du téléchargement du modèle",
            "Préparation du téléchargement...",
            "Lecture en cours",
            "Aucun média en cours de lecture",
            "Artiste inconnu",
            "Médias",
            "Minuteur",
            "Audio",
        ],
    ),
    (
        "de",
        [
            "NEU",
            "Schließen",
            "Ungültiges Installationsverzeichnis für die Deinstallation.",
            "Fortschritt beim Modell-Download",
            "Download wird vorbereitet...",
            "Aktuelle Wiedergabe",
            "Keine Medienwiedergabe",
            "Unbekannter Künstler",
            "Medien",
            "Timer",
            "Audio",
        ],
    ),
    (
        "ja",
        [
            "新着",
            "閉じる",
            "アンインストール用のインストール先フォルダーが無効です。",
            "モデルのダウンロード進行状況",
            "ダウンロードを準備しています...",
            "再生中",
            "再生中のメディアはありません",
            "不明なアーティスト",
            "メディア",
            "タイマー",
            "オーディオ",
        ],
    ),
    (
        "zh",
        [
            "新",
            "关闭",
            "用于卸载的安装目录无效。",
            "模型下载进度",
            "正在准备下载...",
            "正在播放",
            "当前无媒体播放",
            "未知艺术家",
            "媒体",
            "计时器",
            "音频",
        ],
    ),
    (
        "ko",
        [
            "신규",
            "닫기",
            "제거할 설치 디렉터리가 올바르지 않습니다.",
            "모델 다운로드 진행률",
            "다운로드 준비 중...",
            "지금 재생 중",
            "재생 중인 미디어 없음",
            "알 수 없는 아티스트",
            "미디어",
            "타이머",
            "오디오",
        ],
    ),
    (
        "pt",
        [
            "NOVO",
            "Fechar",
            "Diretório de instalação inválido para desinstalação.",
            "Progresso do download do modelo",
            "Preparando download...",
            "Reproduzindo agora",
            "Nenhuma mídia em reprodução",
            "Artista desconhecido",
            "Mídia",
            "Temporizador",
            "Áudio",
        ],
    ),
    (
        "ru",
        [
            "НОВОЕ",
            "Закрыть",
            "Недопустимый каталог установки для удаления.",
            "Ход загрузки модели",
            "Подготовка к загрузке...",
            "Сейчас играет",
            "Нет воспроизводимого медиа",
            "Неизвестный исполнитель",
            "Медиа",
            "Таймер",
            "Аудио",
        ],
    ),
    (
        "ar",
        [
            "جديد",
            "إغلاق",
            "مسار التثبيت غير صالح لإلغاء التثبيت.",
            "تقدم تنزيل النموذج",
            "جاري تحضير التنزيل...",
            "قيد التشغيل الآن",
            "لا توجد وسائط قيد التشغيل",
            "فنان غير معروف",
            "الوسائط",
            "المؤقت",
            "الصوت",
        ],
    ),
    (
        "hi",
        [
            "नया",
            "बंद करें",
            "अनइंस्टॉल के लिए अमान्य इंस्टॉलेशन निर्देशिका।",
            "मॉडल डाउनलोड प्रगति",
            "डाउनलोड की तैयारी हो रही है...",
            "अभी चल रहा है",
            "कोई मीडिया नहीं चल रहा है",
            "अज्ञात कलाकार",
            "मीडिया",
            "टाइमर",
            "ऑडियो",
        ],
    ),
    (
        "it",
        [
            "NUOVO",
            "Chiudi",
            "Directory di installazione non valida per la disinstallazione.",
            "Avanzamento download del modello",
            "Preparazione del download...",
            "In riproduzione",
            "Nessun contenuto in riproduzione",
            "Artista sconosciuto",
            "Multimedia",
            "Timer",
            "Audio",
        ],
    ),
    (
        "tr",
        [
            "YENİ",
            "Kapat",
            "Kaldırma işlemi için geçersiz kurulum dizini.",
            "Model indirme ilerlemesi",
            "İndirme hazırlanıyor...",
            "Şimdi Oynatılıyor",
            "Oynatılan medya yok",
            "Bilinmeyen Sanatçı",
            "Medya",
            "Zamanlayıcı",
            "Ses",
        ],
    ),
    (
        "pl",
        [
            "NOWOŚĆ",
            "Zamknij",
            "Nieprawidłowy katalog instalacyjny do odinstalowania.",
            "Postęp pobierania modelu",
            "Przygotowywanie pobierania...",
            "Teraz odtwarzane",
            "Brak odtwarzanych multimediów",
            "Nieznany wykonawca",
            "Multimedia",
            "Minutnik",
            "Dźwięk",
        ],
    ),
    (
        "nl",
        [
            "NIEUW",
            "Sluiten",
            "Ongeldige installatiemap voor verwijderen.",
            "Voortgang modeldownload",
            "Download voorbereiden...",
            "Nu afspelend",
            "Geen media wordt afgespeeld",
            "Onbekende artiest",
            "Media",
            "Timer",
            "Audio",
        ],
    ),
    (
        "id",
        [
            "BARU",
            "Tutup",
            "Direktori instalasi tidak valid untuk pencopotan.",
            "Progres unduhan model",
            "Menyiapkan unduhan...",
            "Sedang Diputar",
            "Tidak ada media yang diputar",
            "Artis Tidak Dikenal",
            "Media",
            "Pengatur Waktu",
            "Audio",
        ],
    ),
];

/// Resolves the default BCP-47 culture tag for a short language code.
#[must_use]
pub fn resolve_default_culture(lang: &str) -> &'static str {
    match lang.to_ascii_lowercase().as_str() {
        "vi" => "vi-VN",
        "zh" => "zh-CN",
        "pt" => "pt-BR",
        "ru" => "ru-RU",
        "ar" => "ar-SA",
        "ko" => "ko-KR",
        "es" => "es-ES",
        "fr" => "fr-FR",
        "de" => "de-DE",
        "ja" => "ja-JP",
        "hi" => "hi-IN",
        "it" => "it-IT",
        "tr" => "tr-TR",
        "pl" => "pl-PL",
        "nl" => "nl-NL",
        "id" => "id-ID",
        _ => "en-US",
    }
}

/// Returns `true` when `culture` uses right-to-left script direction.
#[must_use]
pub fn is_rtl_culture(culture: &str) -> bool {
    let primary = culture.split(['-', '_']).next().unwrap_or(culture);
    matches!(
        primary.to_ascii_lowercase().as_str(),
        "ar" | "he" | "iw" | "fa" | "ur" | "ps" | "sd" | "ug" | "yi" | "dv" | "syr"
    )
}

/// Maps RTL boolean to WPF `FlowDirection` integer (`1` = RTL, `0` = LTR).
#[must_use]
pub const fn resolve_flow_direction(is_rtl: bool) -> i32 {
    if is_rtl { 1 } else { 0 }
}

/// Seeds the 11 critical UI fallback keys matching `LocalizationService.ApplyBuiltInDefaults`.
pub(crate) fn apply_built_in_defaults<S: BuildHasher>(
    code: &str,
    dict: &mut HashMap<String, String, S>,
) {
    let values = BUILT_IN_DEFAULTS
        .iter()
        .find(|(lang, _)| lang.eq_ignore_ascii_case(code))
        .map_or(EN_DEFAULTS, |(_, vals)| *vals);
    for (k, v) in DEFAULT_KEYS.into_iter().zip(values) {
        dict.insert(k.to_owned(), v.to_owned());
    }
}
