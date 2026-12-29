//! Embedded baseline locale JSON payloads and built-in fallback key defaults.

use std::io::Read as _;

use flate2::read::DeflateDecoder;

/// Preferred display order of built-in V-Notch languages.
pub const DEFAULT_LANGUAGE_ORDER: &[&str] = &[
    "en", "vi", "zh", "pt", "ru", "ar", "ko", "es", "fr", "de", "ja", "hi", "it", "tr", "pl", "nl",
    "id",
];

pub(crate) enum EmbeddedLocalePayload {
    StaticEn,
    Deflated {
        bytes: &'static [u8],
        uncompressed_len: usize,
    },
}

pub(crate) struct EmbeddedLocaleEntry {
    pub code: &'static str,
    pub meta: Option<(&'static str, &'static str)>,
    pub payload: EmbeddedLocalePayload,
}

include!(concat!(env!("OUT_DIR"), "/embedded_locales.rs"));

#[inline]
pub(crate) const fn embedded_key_count() -> usize {
    EMBEDDED_KEY_ENDS.len()
}

#[inline]
pub(crate) fn embedded_key(index: usize) -> Option<&'static str> {
    let end = *EMBEDDED_KEY_ENDS.get(index)? as usize;
    let start = if index == 0 {
        0
    } else {
        *EMBEDDED_KEY_ENDS.get(index - 1)? as usize
    };
    EMBEDDED_KEY_BLOB.get(start..end)
}

pub(crate) fn for_each_embedded_en(mut emit: impl FnMut(&'static str, &'static str)) {
    let mut val_start = 0_usize;
    let mut key_start = 0_usize;
    for (&val_end_u32, &key_end_u32) in EMBEDDED_EN_VAL_ENDS.iter().zip(EMBEDDED_KEY_ENDS.iter()) {
        let key_end = key_end_u32 as usize;
        let val_end = val_end_u32 as usize;
        if let (Some(key), Some(val)) = (
            EMBEDDED_KEY_BLOB.get(key_start..key_end),
            EMBEDDED_EN_VAL_BLOB.get(val_start..val_end),
        ) {
            emit(key, val);
        }
        key_start = key_end;
        val_start = val_end;
    }
}

fn read_varint(bytes: &[u8], cursor: &mut usize) -> Option<usize> {
    let mut result = 0_usize;
    let mut shift = 0_u32;
    while *cursor < bytes.len() {
        let byte = bytes[*cursor];
        *cursor += 1;
        if shift >= usize::BITS {
            return None;
        }
        result |= usize::from(byte & 0x7F) << shift;
        if (byte & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

pub(crate) fn for_each_embedded_deflated(
    compressed: &[u8],
    uncompressed_len: usize,
    scratch: &mut Vec<u8>,
    mut emit: impl FnMut(&'static str, &str),
) {
    scratch.clear();
    if scratch.capacity() < uncompressed_len {
        scratch.reserve(uncompressed_len - scratch.len());
    }
    let mut decoder = DeflateDecoder::new(compressed);
    if decoder.read_to_end(scratch).is_err() {
        return;
    }
    let data = scratch.as_slice();
    let mut cursor = 0_usize;
    let mut prev_plus_one = 0_usize;
    while cursor < data.len() {
        let Some(delta) = read_varint(data, &mut cursor) else {
            break;
        };
        let Some(val_len) = read_varint(data, &mut cursor) else {
            break;
        };
        let Some(key_idx) = prev_plus_one.checked_add(delta) else {
            break;
        };
        prev_plus_one = key_idx.saturating_add(1);
        let Some(end) = cursor.checked_add(val_len) else {
            break;
        };
        let Some(val_bytes) = data.get(cursor..end) else {
            break;
        };
        cursor = end;
        if let (Some(key), Ok(val)) = (embedded_key(key_idx), std::str::from_utf8(val_bytes)) {
            emit(key, val);
        }
    }
}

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
    let bytes = lang.as_bytes();
    if bytes.len() != 2 {
        return "en-US";
    }
    match [bytes[0].to_ascii_lowercase(), bytes[1].to_ascii_lowercase()] {
        [b'v', b'i'] => "vi-VN",
        [b'z', b'h'] => "zh-CN",
        [b'p', b't'] => "pt-BR",
        [b'r', b'u'] => "ru-RU",
        [b'a', b'r'] => "ar-SA",
        [b'k', b'o'] => "ko-KR",
        [b'e', b's'] => "es-ES",
        [b'f', b'r'] => "fr-FR",
        [b'd', b'e'] => "de-DE",
        [b'j', b'a'] => "ja-JP",
        [b'h', b'i'] => "hi-IN",
        [b'i', b't'] => "it-IT",
        [b't', b'r'] => "tr-TR",
        [b'p', b'l'] => "pl-PL",
        [b'n', b'l'] => "nl-NL",
        [b'i', b'd'] => "id-ID",
        _ => "en-US",
    }
}

/// Returns `true` when `culture` uses right-to-left script direction.
#[must_use]
pub fn is_rtl_culture(culture: &str) -> bool {
    let primary = culture.split(['-', '_']).next().unwrap_or(culture);
    let b = primary.as_bytes();
    match b.len() {
        2 => matches!(
            &[b[0].to_ascii_lowercase(), b[1].to_ascii_lowercase()],
            b"ar" | b"he" | b"iw" | b"fa" | b"ur" | b"ps" | b"sd" | b"ug" | b"yi" | b"dv"
        ),
        3 => primary.eq_ignore_ascii_case("syr"),
        _ => false,
    }
}

/// Maps RTL boolean to WPF `FlowDirection` integer (`1` = RTL, `0` = LTR).
#[must_use]
pub const fn resolve_flow_direction(is_rtl: bool) -> i32 {
    if is_rtl { 1 } else { 0 }
}

/// Seeds the 11 critical UI fallback keys matching `LocalizationService.ApplyBuiltInDefaults`.
pub(crate) fn for_each_built_in_default(
    code: &str,
    mut emit: impl FnMut(&'static str, &'static str),
) {
    let values = BUILT_IN_DEFAULTS
        .iter()
        .find(|(lang, _)| lang.eq_ignore_ascii_case(code))
        .map_or(EN_DEFAULTS, |(_, vals)| *vals);
    for (k, v) in DEFAULT_KEYS.into_iter().zip(values) {
        emit(k, v);
    }
}
