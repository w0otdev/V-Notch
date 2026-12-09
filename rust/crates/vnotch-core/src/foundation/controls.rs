//! UI control math and formatting: `WordClock`, Progress, Timer, `CalendarStrip`,
//! `AnalogClock`, `ElasticSlider`, and `HighlightedText`.

use std::fmt::Write;

use crate::VnCoreError;

const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
const TICKS_PER_HOUR: i64 = 60 * TICKS_PER_MINUTE;
const TICKS_PER_DAY: i64 = 24 * TICKS_PER_HOUR;

#[allow(
    clippy::cast_precision_loss,
    reason = "Approximate upper bound check against i64::MAX matching C++ TimerFormatting"
)]
const MAX_MILLIS_F64: f64 = (i64::MAX / 10_000) as f64;
#[allow(
    clippy::cast_precision_loss,
    reason = "Upper bound check against i64::MAX matching C++ TimerFormatting"
)]
const MAX_TICKS_F64: f64 = i64::MAX as f64;

/// Calendar strip total day cells (`11`).
pub const CALENDAR_TOTAL_DAYS: i32 = 11;
/// Calendar day cell width in DIPs.
pub const CALENDAR_CELL_WIDTH: f64 = 30.0;
/// Calendar highlight circle diameter in DIPs.
pub const CALENDAR_HIGHLIGHT_DIAMETER: f64 = 24.0;

const EN_ONES: [&str; 12] = [
    "Twelve", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten",
    "Eleven",
];
const EN_TEENS: [&str; 10] = [
    "Ten",
    "Eleven",
    "Twelve",
    "Thirteen",
    "Fourteen",
    "Fifteen",
    "Sixteen",
    "Seventeen",
    "Eighteen",
    "Nineteen",
];
const EN_TENS: [&str; 6] = ["", "", "Twenty", "Thirty", "Forty", "Fifty"];
const VI_UNITS: [&str; 10] = [
    "không", "một", "hai", "ba", "bốn", "năm", "sáu", "bảy", "tám", "chín",
];
const ES_SMALL: [&str; 30] = [
    "cero",
    "uno",
    "dos",
    "tres",
    "cuatro",
    "cinco",
    "seis",
    "siete",
    "ocho",
    "nueve",
    "diez",
    "once",
    "doce",
    "trece",
    "catorce",
    "quince",
    "dieciséis",
    "diecisiete",
    "dieciocho",
    "diecinueve",
    "veinte",
    "veintiuno",
    "veintidós",
    "veintitrés",
    "veinticuatro",
    "veinticinco",
    "veintiséis",
    "veintisiete",
    "veintiocho",
    "veintinueve",
];
const ES_TENS: [&str; 6] = ["", "", "veinte", "treinta", "cuarenta", "cincuenta"];
const FR_SMALL: [&str; 20] = [
    "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix", "onze",
    "douze", "treize", "quatorze", "quinze", "seize", "dix-sept", "dix-huit", "dix-neuf",
];
const FR_TENS: [&str; 6] = ["", "", "vingt", "trente", "quarante", "cinquante"];
const DE_SMALL: [&str; 20] = [
    "null",
    "eins",
    "zwei",
    "drei",
    "vier",
    "fünf",
    "sechs",
    "sieben",
    "acht",
    "neun",
    "zehn",
    "elf",
    "zwölf",
    "dreizehn",
    "vierzehn",
    "fünfzehn",
    "sechzehn",
    "siebzehn",
    "achtzehn",
    "neunzehn",
];
const DE_TENS: [&str; 6] = ["", "", "zwanzig", "dreißig", "vierzig", "fünfzig"];
const JA_DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
const HI_NUMBERS: [&str; 60] = [
    "शून्य",
    "एक",
    "दो",
    "तीन",
    "चार",
    "पाँच",
    "छह",
    "सात",
    "आठ",
    "नौ",
    "दस",
    "ग्यारह",
    "बारह",
    "तेरह",
    "चौदह",
    "पंद्रह",
    "सोलह",
    "सत्रह",
    "अठारह",
    "उन्नीस",
    "बीस",
    "इक्कीस",
    "बाईस",
    "तेईस",
    "चौबीस",
    "पच्चीस",
    "छब्बीस",
    "सत्ताईस",
    "अट्ठाईस",
    "उनतीस",
    "तीस",
    "इकतीस",
    "बत्तीस",
    "तैंतीस",
    "चौंतीस",
    "पैंतीस",
    "छत्तीस",
    "सैंतीस",
    "अड़तीस",
    "उनतालीस",
    "चालीस",
    "इकतालीस",
    "बयालीस",
    "तैंतालीस",
    "चवालीस",
    "पैंतालीस",
    "छियालीस",
    "सैंतालीस",
    "अड़तालीस",
    "उनचास",
    "पचास",
    "इक्यावन",
    "बावन",
    "तिरपन",
    "चौवन",
    "पचपन",
    "छप्पन",
    "सत्तावन",
    "अट्ठावन",
    "उनसठ",
];

/// Input parameters for formatting localized word-clock text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WordClockInput<'a> {
    /// Two-letter language code (`en`, `vi`, `es`, `fr`, `de`, `ja`, `hi`).
    pub lang: &'a str,
    /// Hour in 24-hour clock (wrapped modulo 24).
    pub hour24: i32,
    /// Minute (`0..=59`, clamped).
    pub minute: i32,
    /// Localized prefix line (e.g. `"It is"`).
    pub prefix: &'a str,
    /// Localized exact-hour suffix (e.g. `"O'Clock"`).
    pub oclock: &'a str,
}

/// Formats localized word-clock text matching `WordClockFormatting.cpp`.
#[must_use]
pub fn word_clock_format_time(input: &WordClockInput<'_>) -> String {
    let h24 = usize::try_from(input.hour24.rem_euclid(24)).unwrap_or(0);
    let min = usize::try_from(input.minute.clamp(0, 59)).unwrap_or(0);
    let hour12 = if h24.is_multiple_of(12) { 12 } else { h24 % 12 };
    let mut out = String::with_capacity(64);

    match input.lang {
        "vi" => format_word_clock_vi(&mut out, input.prefix, hour12, min),
        "es" => format_word_clock_es(&mut out, input, hour12, min),
        "fr" => format_word_clock_fr(&mut out, input, hour12, min),
        "de" => format_word_clock_de(&mut out, input.prefix, hour12, min),
        "ja" => format_word_clock_ja(&mut out, input, hour12, min),
        "hi" => format_word_clock_hi(&mut out, input, hour12, min),
        "zh" => format_word_clock_zh(&mut out, input, hour12, min),
        "ko" => format_word_clock_ko(&mut out, input, hour12, min),
        "ar" => format_word_clock_ar(&mut out, input, hour12, min),
        "id" => format_word_clock_id(&mut out, input, hour12, min),
        "it" => format_word_clock_it(&mut out, input, hour12, min),
        "pt" => format_word_clock_pt(&mut out, input, hour12, min),
        "nl" => format_word_clock_nl(&mut out, input, hour12, min),
        "tr" => format_word_clock_tr(&mut out, input.prefix, hour12, min),
        "ru" => format_word_clock_ru(&mut out, input, hour12, min),
        "pl" => format_word_clock_pl(&mut out, input.prefix, hour12, min),
        _ => {
            out.push_str(input.prefix);
            out.push('\n');
            out.push_str(EN_ONES[h24 % 12]);
            out.push('\n');
            append_en_minute(&mut out, min, input.oclock);
        }
    }
    out
}

fn format_word_clock_vi(out: &mut String, prefix: &str, hour12: usize, min: usize) {
    out.push_str(prefix);
    out.push('\n');
    append_vi_number(out, hour12);
    out.push_str(" giờ");
    if min != 0 {
        out.push('\n');
        if min < 10 {
            out.push_str("lẻ ");
        }
        append_vi_number(out, min);
    }
}

fn format_word_clock_es(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(if hour12 == 1 { "Es la" } else { input.prefix });
    out.push('\n');
    if hour12 == 1 {
        out.push_str("una");
    } else {
        append_es_number(out, hour12);
    }
    out.push('\n');
    if min == 0 {
        out.push_str(input.oclock);
    } else {
        out.push_str("y ");
        append_es_number(out, min);
    }
}

fn format_word_clock_fr(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    if hour12 == 1 {
        out.push_str("une heure");
    } else {
        append_fr_number(out, hour12, false);
        out.push_str(" heures");
    }
    out.push('\n');
    if min == 0 {
        out.push_str(input.oclock);
    } else {
        append_fr_number(out, min, true);
    }
}

fn format_word_clock_de(out: &mut String, prefix: &str, hour12: usize, min: usize) {
    out.push_str(prefix);
    out.push('\n');
    if hour12 == 1 {
        out.push_str("ein");
    } else {
        append_de_number(out, hour12);
    }
    out.push_str(" Uhr");
    if min != 0 {
        out.push('\n');
        append_de_number(out, min);
    }
}

fn format_word_clock_ja(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    if min == 0 {
        out.push_str(input.oclock);
        append_ja_number(out, hour12);
        out.push('時');
    } else {
        append_ja_number(out, hour12);
        out.push_str("時\n");
        append_ja_number(out, min);
        out.push('分');
    }
}

fn format_word_clock_hi(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    out.push_str(HI_NUMBERS[hour12]);
    if min == 0 {
        out.push(' ');
        out.push_str(input.oclock);
    } else {
        out.push_str(" बजकर\n");
        out.push_str(HI_NUMBERS[min]);
        out.push_str(" मिनट");
    }
}

const ZH_HOURS: [&str; 12] = [
    "十二", "一", "两", "三", "四", "五", "六", "七", "八", "九", "十", "十一",
];

fn format_word_clock_zh(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    out.push_str(ZH_HOURS[hour12 % 12]);
    if min == 0 {
        out.push_str(if input.oclock.is_empty() {
            "点整"
        } else {
            input.oclock
        });
    } else {
        out.push_str("点\n");
        if min < 10 {
            out.push('零');
        }
        append_ja_number(out, min);
        out.push('分');
    }
}

const KO_HOURS: [&str; 12] = [
    "열두", "한", "두", "세", "네", "다섯", "여섯", "일곱", "여덟", "아홉", "열", "열한",
];
const KO_SINO: [&str; 10] = ["영", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"];

fn append_ko_sino_number(out: &mut String, value: usize) {
    if value < 10 {
        out.push_str(KO_SINO[value]);
        return;
    }
    let tens = value / 10;
    let unit = value % 10;
    if tens > 1 {
        out.push_str(KO_SINO[tens]);
    }
    out.push('십');
    if unit != 0 {
        out.push_str(KO_SINO[unit]);
    }
}

fn format_word_clock_ko(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    out.push_str(KO_HOURS[hour12 % 12]);
    out.push('시');
    if min == 0 {
        if !input.oclock.is_empty() {
            out.push('\n');
            out.push_str(input.oclock);
        }
    } else {
        out.push('\n');
        append_ko_sino_number(out, min);
        out.push('분');
    }
}

const AR_HOURS: [&str; 12] = [
    "الثانية عشرة",
    "الواحدة",
    "الثانية",
    "الثالثة",
    "الرابعة",
    "الخامسة",
    "السادسة",
    "السابعة",
    "الثامنة",
    "التاسعة",
    "العاشرة",
    "الحادية عشرة",
];
const AR_UNITS: [&str; 10] = [
    "صفر",
    "واحدة",
    "اثنتان",
    "ثلاث",
    "أربع",
    "خمس",
    "ست",
    "سبع",
    "ثمان",
    "تسع",
];
const AR_TEENS: [&str; 10] = [
    "عشر",
    "إحدى عشرة",
    "اثنتا عشرة",
    "ثلاث عشرة",
    "أربع عشرة",
    "خمس عشرة",
    "ست عشرة",
    "سبع عشرة",
    "ثماني عشرة",
    "تسع عشرة",
];
const AR_TENS: [&str; 6] = ["", "", "عشرون", "ثلاثون", "أربعون", "خمسون"];

fn append_ar_minute(out: &mut String, value: usize) {
    if value < 10 {
        out.push_str(AR_UNITS[value]);
    } else if value < 20 {
        out.push_str(AR_TEENS[value - 10]);
    } else {
        let unit = value % 10;
        if unit != 0 {
            out.push_str(AR_UNITS[unit]);
            out.push_str(" و");
        }
        out.push_str(AR_TENS[value / 10]);
    }
}

fn format_word_clock_ar(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    out.push_str(AR_HOURS[hour12 % 12]);
    if min == 0 {
        if !input.oclock.is_empty() {
            out.push('\n');
            out.push_str(input.oclock);
        }
    } else {
        out.push_str("\nو");
        append_ar_minute(out, min);
    }
}

const ID_UNITS: [&str; 10] = [
    "nol", "satu", "dua", "tiga", "empat", "lima", "enam", "tujuh", "delapan", "sembilan",
];

fn append_id_number(out: &mut String, value: usize) {
    if value < 10 {
        out.push_str(ID_UNITS[value]);
    } else if value == 10 {
        out.push_str("sepuluh");
    } else if value == 11 {
        out.push_str("sebelas");
    } else if value < 20 {
        out.push_str(ID_UNITS[value - 10]);
        out.push_str(" belas");
    } else {
        out.push_str(ID_UNITS[value / 10]);
        out.push_str(" puluh");
        let unit = value % 10;
        if unit != 0 {
            out.push(' ');
            out.push_str(ID_UNITS[unit]);
        }
    }
}

fn format_word_clock_id(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    append_id_number(out, hour12);
    if min == 0 {
        if !input.oclock.is_empty() {
            out.push('\n');
            out.push_str(input.oclock);
        }
    } else {
        out.push_str("\nlewat ");
        append_id_number(out, min);
    }
}

const IT_SMALL: [&str; 20] = [
    "zero",
    "uno",
    "due",
    "tre",
    "quattro",
    "cinque",
    "sei",
    "sette",
    "otto",
    "nove",
    "dieci",
    "undici",
    "dodici",
    "tredici",
    "quattordici",
    "quindici",
    "sedici",
    "diciassette",
    "diciotto",
    "diciannove",
];
const IT_TENS: [&str; 6] = ["", "", "venti", "trenta", "quaranta", "cinquanta"];

fn append_it_number(out: &mut String, value: usize) {
    if value < IT_SMALL.len() {
        out.push_str(IT_SMALL[value]);
        return;
    }
    let tens = IT_TENS[value / 10];
    let unit = value % 10;
    if unit == 1 || unit == 8 {
        out.push_str(&tens[..tens.len() - 1]);
    } else {
        out.push_str(tens);
    }
    if unit != 0 {
        out.push_str(IT_SMALL[unit]);
    }
}

fn format_word_clock_it(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(if hour12 == 1 { "È l'" } else { input.prefix });
    out.push('\n');
    if hour12 == 1 {
        out.push_str("una");
    } else {
        append_it_number(out, hour12);
    }
    if min == 0 {
        if !input.oclock.is_empty() {
            out.push('\n');
            out.push_str(input.oclock);
        }
    } else {
        out.push_str("\ne ");
        append_it_number(out, min);
    }
}

const PT_SMALL: [&str; 20] = [
    "zero",
    "um",
    "dois",
    "três",
    "quatro",
    "cinco",
    "seis",
    "sete",
    "oito",
    "nove",
    "dez",
    "onze",
    "doze",
    "treze",
    "catorze",
    "quinze",
    "dezesseis",
    "dezessete",
    "dezoito",
    "dezenove",
];
const PT_TENS: [&str; 6] = ["", "", "vinte", "trinta", "quarenta", "cinquenta"];

fn append_pt_number(out: &mut String, value: usize) {
    if value < PT_SMALL.len() {
        out.push_str(PT_SMALL[value]);
        return;
    }
    out.push_str(PT_TENS[value / 10]);
    let unit = value % 10;
    if unit != 0 {
        out.push_str(" e ");
        out.push_str(PT_SMALL[unit]);
    }
}

fn format_word_clock_pt(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(if hour12 == 1 { "É" } else { input.prefix });
    out.push('\n');
    match hour12 {
        1 => out.push_str("uma"),
        2 => out.push_str("duas"),
        _ => append_pt_number(out, hour12),
    }
    if min == 0 {
        if hour12 == 1 {
            out.push_str("\nhora");
        } else if !input.oclock.is_empty() {
            out.push('\n');
            out.push_str(input.oclock);
        }
    } else {
        out.push_str("\ne ");
        append_pt_number(out, min);
    }
}

const NL_SMALL: [&str; 20] = [
    "nul",
    "een",
    "twee",
    "drie",
    "vier",
    "vijf",
    "zes",
    "zeven",
    "acht",
    "negen",
    "tien",
    "elf",
    "twaalf",
    "dertien",
    "veertien",
    "vijftien",
    "zestien",
    "zeventien",
    "achttien",
    "negentien",
];
const NL_TENS: [&str; 6] = ["", "", "twintig", "dertig", "veertig", "vijftig"];

fn append_nl_number(out: &mut String, value: usize) {
    if value < NL_SMALL.len() {
        out.push_str(NL_SMALL[value]);
        return;
    }
    let unit = value % 10;
    if unit == 0 {
        out.push_str(NL_TENS[value / 10]);
        return;
    }
    out.push_str(NL_SMALL[unit]);
    out.push_str(if unit == 2 || unit == 3 { "ën" } else { "en" });
    out.push_str(NL_TENS[value / 10]);
}

fn format_word_clock_nl(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    append_nl_number(out, hour12);
    out.push(' ');
    out.push_str(if input.oclock.is_empty() {
        "uur"
    } else {
        input.oclock
    });
    if min != 0 {
        out.push('\n');
        append_nl_number(out, min);
    }
}

const TR_UNITS: [&str; 10] = [
    "sıfır", "bir", "iki", "üç", "dört", "beş", "altı", "yedi", "sekiz", "dokuz",
];
const TR_TENS: [&str; 6] = ["", "on", "yirmi", "otuz", "kırk", "elli"];

fn append_tr_number(out: &mut String, value: usize) {
    if value < 10 {
        out.push_str(TR_UNITS[value]);
        return;
    }
    out.push_str(TR_TENS[value / 10]);
    let unit = value % 10;
    if unit != 0 {
        out.push(' ');
        out.push_str(TR_UNITS[unit]);
    }
}

fn format_word_clock_tr(out: &mut String, prefix: &str, hour12: usize, min: usize) {
    out.push_str(prefix);
    out.push('\n');
    append_tr_number(out, hour12);
    if min != 0 {
        out.push('\n');
        append_tr_number(out, min);
    }
}

const RU_SMALL: [&str; 20] = [
    "ноль",
    "один",
    "два",
    "три",
    "четыре",
    "пять",
    "шесть",
    "семь",
    "восемь",
    "девять",
    "десять",
    "одиннадцать",
    "двенадцать",
    "тринадцать",
    "четырнадцать",
    "пятнадцать",
    "шестнадцать",
    "семнадцать",
    "восемнадцать",
    "девятнадцать",
];
const RU_TENS: [&str; 6] = ["", "", "двадцать", "тридцать", "сорок", "пятьдесят"];

fn append_ru_number(out: &mut String, value: usize, feminine: bool) {
    if value < RU_SMALL.len() {
        out.push_str(match (feminine, value) {
            (true, 1) => "одна",
            (true, 2) => "две",
            _ => RU_SMALL[value],
        });
        return;
    }
    out.push_str(RU_TENS[value / 10]);
    let unit = value % 10;
    if unit != 0 {
        out.push(' ');
        out.push_str(match (feminine, unit) {
            (true, 1) => "одна",
            (true, 2) => "две",
            _ => RU_SMALL[unit],
        });
    }
}

fn format_word_clock_ru(out: &mut String, input: &WordClockInput<'_>, hour12: usize, min: usize) {
    out.push_str(input.prefix);
    out.push('\n');
    if hour12 == 1 {
        out.push_str("час");
    } else {
        append_ru_number(out, hour12, false);
        out.push_str(match hour12 {
            2..=4 => " часа",
            _ => " часов",
        });
    }
    if min == 0 {
        if !input.oclock.is_empty() {
            out.push('\n');
            out.push_str(input.oclock);
        }
    } else {
        out.push('\n');
        append_ru_number(out, min, true);
    }
}

const PL_HOURS: [&str; 12] = [
    "dwunasta",
    "pierwsza",
    "druga",
    "trzecia",
    "czwarta",
    "piąta",
    "szósta",
    "siódma",
    "ósma",
    "dziewiąta",
    "dziesiąta",
    "jedenasta",
];
const PL_SMALL: [&str; 20] = [
    "zero",
    "jeden",
    "dwa",
    "trzy",
    "cztery",
    "pięć",
    "sześć",
    "siedem",
    "osiem",
    "dziewięć",
    "dziesięć",
    "jedenaście",
    "dwanaście",
    "trzynaście",
    "czternaście",
    "piętnaście",
    "szesnaście",
    "siedemnaście",
    "osiemnaście",
    "dziewiętnaście",
];
const PL_TENS: [&str; 6] = [
    "",
    "",
    "dwadzieścia",
    "trzydzieści",
    "czterdzieści",
    "pięćdziesiąt",
];

fn append_pl_number(out: &mut String, value: usize) {
    if value < PL_SMALL.len() {
        out.push_str(PL_SMALL[value]);
        return;
    }
    out.push_str(PL_TENS[value / 10]);
    let unit = value % 10;
    if unit != 0 {
        out.push(' ');
        out.push_str(PL_SMALL[unit]);
    }
}

fn format_word_clock_pl(out: &mut String, prefix: &str, hour12: usize, min: usize) {
    out.push_str(prefix);
    out.push('\n');
    out.push_str(PL_HOURS[hour12 % 12]);
    if min != 0 {
        out.push('\n');
        append_pl_number(out, min);
    }
}

fn append_vi_number(out: &mut String, value: usize) {
    if value < 10 {
        out.push_str(VI_UNITS[value]);
        return;
    }
    if value < 20 {
        if value == 10 {
            out.push_str("mười");
            return;
        }
        out.push_str("mười ");
        out.push_str(if value == 15 {
            "lăm"
        } else {
            VI_UNITS[value - 10]
        });
        return;
    }
    out.push_str(VI_UNITS[value / 10]);
    match value % 10 {
        0 => out.push_str(" mươi"),
        1 => out.push_str(" mươi mốt"),
        5 => out.push_str(" mươi lăm"),
        u => {
            out.push_str(" mươi ");
            out.push_str(VI_UNITS[u]);
        }
    }
}

fn append_es_number(out: &mut String, value: usize) {
    if value < ES_SMALL.len() {
        out.push_str(ES_SMALL[value]);
        return;
    }
    out.push_str(ES_TENS[value / 10]);
    let unit = value % 10;
    if unit != 0 {
        out.push_str(" y ");
        out.push_str(ES_SMALL[unit]);
    }
}

fn append_fr_number(out: &mut String, value: usize, feminine_one: bool) {
    if value < FR_SMALL.len() {
        out.push_str(if feminine_one && value == 1 {
            "une"
        } else {
            FR_SMALL[value]
        });
        return;
    }
    out.push_str(FR_TENS[value / 10]);
    match value % 10 {
        0 => {}
        1 => out.push_str(if feminine_one { "-et-une" } else { "-et-un" }),
        u => {
            out.push('-');
            out.push_str(FR_SMALL[u]);
        }
    }
}

fn append_de_number(out: &mut String, value: usize) {
    if value < DE_SMALL.len() {
        out.push_str(DE_SMALL[value]);
        return;
    }
    let unit = value % 10;
    if unit == 0 {
        out.push_str(DE_TENS[value / 10]);
        return;
    }
    out.push_str(if unit == 1 { "ein" } else { DE_SMALL[unit] });
    out.push_str("und");
    out.push_str(DE_TENS[value / 10]);
}

fn append_ja_number(out: &mut String, value: usize) {
    if value < 10 {
        out.push_str(JA_DIGITS[value]);
        return;
    }
    let tens = value / 10;
    let unit = value % 10;
    if tens > 1 {
        out.push_str(JA_DIGITS[tens]);
    }
    out.push('十');
    if unit != 0 {
        out.push_str(JA_DIGITS[unit]);
    }
}

fn append_en_minute(out: &mut String, minute: usize, oclock: &str) {
    if minute == 0 {
        out.push_str(oclock);
    } else if minute < 10 {
        out.push_str("Oh ");
        out.push_str(EN_ONES[minute]);
    } else if minute < 20 {
        out.push_str(EN_TEENS[minute - 10]);
    } else {
        out.push_str(EN_TENS[minute / 10]);
        let unit = minute % 10;
        if unit != 0 {
            out.push(' ');
            out.push_str(EN_ONES[unit]);
        }
    }
}

/// Input parameters for media progress tick interpolation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressInterpolateInput {
    /// Last observed playhead position in 100-ns ticks.
    pub last_position_ticks: i64,
    /// Total track duration in 100-ns ticks.
    pub duration_ticks: i64,
    /// Elapsed wall-clock time since `last_position_ticks` in 100-ns ticks.
    pub elapsed_ticks: i64,
    /// Playback speed multiplier (`1.0` nominal).
    pub playback_rate: f64,
    /// Whether media is currently playing.
    pub is_playing: bool,
    /// Whether interpolation uses the 3600s throttled cap.
    pub is_throttled: bool,
    /// Whether source is web/YouTube (600s cap vs 30s default cap).
    pub is_web_or_youtube: bool,
}

/// Interpolates playhead position ticks and normalized ratio `[0.0, 1.0]`.
#[must_use]
pub fn progress_interpolate_ticks(input: &ProgressInterpolateInput) -> (i64, f64) {
    if input.duration_ticks <= 0 {
        return (0, 0.0);
    }
    let mut display = input.last_position_ticks;
    if input.is_playing {
        let cap_seconds = if input.is_throttled {
            3600
        } else if input.is_web_or_youtube {
            600
        } else {
            30
        };
        let clamped_elapsed = input.elapsed_ticks.min(cap_seconds * TICKS_PER_SECOND);
        if clamped_elapsed > 0 {
            let rate = if input.playback_rate.is_finite() && input.playback_rate >= 0.0 {
                input.playback_rate.min(16.0)
            } else {
                1.0
            };
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                reason = "Clamped elapsed <= 3600s * 16 fits well inside i64"
            )]
            let delta = ((clamped_elapsed as f64) * rate) as i64;
            display = display.saturating_add(delta);
        }
    }
    let clamped = display.clamp(0, input.duration_ticks);
    #[allow(
        clippy::cast_precision_loss,
        reason = "Track duration ratio uses f64 division"
    )]
    let ratio = (clamped as f64) / (input.duration_ticks as f64);
    (clamped, ratio)
}

/// Formats media progress ticks as `"m:ss"` or `"h:mm:ss"`.
#[must_use]
pub fn progress_format_time(time_ticks: i64) -> String {
    let ticks = time_ticks.clamp(0, 99_999 * TICKS_PER_HOUR);
    let mut out = String::with_capacity(12);
    if ticks >= TICKS_PER_HOUR {
        let hours = ticks / TICKS_PER_HOUR;
        let minutes = (ticks % TICKS_PER_HOUR) / TICKS_PER_MINUTE;
        let seconds = (ticks % TICKS_PER_MINUTE) / TICKS_PER_SECOND;
        let _ = write!(out, "{hours}:{minutes:02}:{seconds:02}");
    } else {
        let minutes = ticks / TICKS_PER_MINUTE;
        let seconds = (ticks % TICKS_PER_MINUTE) / TICKS_PER_SECOND;
        let _ = write!(out, "{minutes}:{seconds:02}");
    }
    out
}

/// Parses user custom timer strings (`"5"`, `"1.5"`, `"03:45"`, `"1:02:03"`, `"1h 30m 15s"`, `"2d"`).
#[must_use]
pub fn timer_parse_custom_time(input: &str) -> Option<i64> {
    let s = input.trim_matches(is_ascii_ws_char);
    if s.is_empty() {
        return None;
    }
    if s.contains(':') {
        return try_parse_colon_duration(s);
    }
    if let Ok(plain_minutes) = parse_strict_f64(s) {
        return try_ticks_from_seconds(plain_minutes * 60.0);
    }
    try_parse_unit_duration(s)
}

#[inline]
const fn is_ascii_ws_char(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n' | '\x0B' | '\x0C')
}

fn parse_strict_f64(s: &str) -> Result<f64, ()> {
    let trimmed = s.trim_matches(is_ascii_ws_char);
    if trimmed.is_empty() || trimmed.len() > 63 || !trimmed.is_ascii() || trimmed.starts_with('+') {
        return Err(());
    }
    let val: f64 = trimmed.parse().map_err(|_| ())?;
    if !val.is_finite() {
        return Err(());
    }
    Ok(val)
}

fn parse_strict_i32(s: &str) -> Option<i32> {
    let trimmed = s.trim_matches(is_ascii_ws_char);
    if trimmed.is_empty() || trimmed.len() > 16 || !trimmed.is_ascii() || trimmed.starts_with('+') {
        return None;
    }
    trimmed.parse::<i32>().ok()
}

fn try_ticks_from_seconds(total_seconds: f64) -> Option<i64> {
    if !total_seconds.is_finite() || total_seconds <= 0.0 {
        return None;
    }
    let millis = total_seconds * 1000.0;
    if !millis.is_finite() || millis >= MAX_MILLIS_F64 || millis <= 0.0 {
        return None;
    }
    let ticks_d = millis * 10_000.0;
    if !ticks_d.is_finite() || ticks_d < 1.0 || ticks_d >= MAX_TICKS_F64 {
        return None;
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Range explicitly verified within [1.0, i64::MAX)"
    )]
    let ticks = ticks_d.round() as i64;
    (ticks > 0).then_some(ticks)
}

fn try_parse_colon_duration(s: &str) -> Option<i64> {
    let mut parts = [""; 4];
    let mut count = 0usize;
    for part in s.split(':') {
        if count >= 4 {
            return None;
        }
        parts[count] = part;
        count += 1;
    }
    match count {
        2 => {
            let mins = parse_strict_i32(parts[0])?;
            let secs = parse_strict_i32(parts[1])?;
            if mins < 0 || !(0..60).contains(&secs) {
                return None;
            }
            try_ticks_from_seconds(f64::from(mins) * 60.0 + f64::from(secs))
        }
        3 => {
            let hrs = parse_strict_i32(parts[0])?;
            let mins = parse_strict_i32(parts[1])?;
            let secs = parse_strict_i32(parts[2])?;
            if hrs < 0 || !(0..60).contains(&mins) || !(0..60).contains(&secs) {
                return None;
            }
            try_ticks_from_seconds(
                f64::from(hrs) * 3600.0 + f64::from(mins) * 60.0 + f64::from(secs),
            )
        }
        _ => None,
    }
}

fn try_parse_unit_duration(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    let mut total_seconds = 0.0;
    let mut i = 0usize;

    while i < bytes.len() {
        while i < bytes.len() && is_ascii_ws_char(char::from(bytes[i])) {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let num_str = scan_unit_number(s, &mut i)?;
        while i < bytes.len() && is_ascii_ws_char(char::from(bytes[i])) {
            i += 1;
        }
        let mult = unit_multiplier(*bytes.get(i)?)?;
        i += 1;
        total_seconds += parse_strict_f64(num_str).ok()? * mult;
    }
    try_ticks_from_seconds(total_seconds)
}

fn scan_unit_number<'a>(s: &'a str, i: &mut usize) -> Option<&'a str> {
    let bytes = s.as_bytes();
    let start = *i;
    while *i < bytes.len() && bytes[*i].is_ascii_digit() {
        *i += 1;
    }
    if *i < bytes.len() && bytes[*i] == b'.' {
        *i += 1;
        let frac_start = *i;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
        if *i == frac_start {
            return None;
        }
    }
    Some(&s[start..*i])
}

#[inline]
const fn unit_multiplier(unit: u8) -> Option<f64> {
    match unit.to_ascii_lowercase() {
        b's' => Some(1.0),
        b'm' => Some(60.0),
        b'h' => Some(3600.0),
        b'd' => Some(86_400.0),
        _ => None,
    }
}

/// Formats remaining timer ticks as `"mm:ss"`, `"hh:mm:ss"`, or `"Xd XXh"`.
#[must_use]
pub fn timer_format_remaining(remaining_ticks: i64) -> String {
    let ticks = remaining_ticks.clamp(0, 99_999 * TICKS_PER_HOUR);
    let mut out = String::with_capacity(16);
    if ticks >= TICKS_PER_DAY {
        let total_days = ticks / TICKS_PER_DAY;
        let hours = (ticks % TICKS_PER_DAY) / TICKS_PER_HOUR;
        let _ = write!(out, "{total_days}d {hours:02}h");
    } else if ticks >= TICKS_PER_HOUR {
        let total_hours = ticks / TICKS_PER_HOUR;
        let minutes = (ticks % TICKS_PER_HOUR) / TICKS_PER_MINUTE;
        let seconds = (ticks % TICKS_PER_MINUTE) / TICKS_PER_SECOND;
        let _ = write!(out, "{total_hours:02}:{minutes:02}:{seconds:02}");
    } else {
        let total_minutes = ticks / TICKS_PER_MINUTE;
        let seconds = (ticks % TICKS_PER_MINUTE) / TICKS_PER_SECOND;
        let _ = write!(out, "{total_minutes:02}:{seconds:02}");
    }
    out
}

/// Adjusts a timer duration up or down by adaptive minute/5-minute/hour steps.
#[must_use]
pub fn timer_compute_adjust_ticks(current_duration_ticks: i64, direction: i32) -> (i64, bool) {
    if direction == 0 {
        return (current_duration_ticks, false);
    }
    let max_ticks = 7 * TICKS_PER_DAY;
    let clamped_current = current_duration_ticks.clamp(0, max_ticks);
    let step = if clamped_current >= TICKS_PER_DAY {
        TICKS_PER_HOUR
    } else if clamped_current >= TICKS_PER_HOUR {
        5 * TICKS_PER_MINUTE
    } else {
        TICKS_PER_MINUTE
    };
    let raw_next = clamped_current + if direction > 0 { step } else { -step };
    let next = raw_next.clamp(TICKS_PER_MINUTE, max_ticks);
    (next, next != current_duration_ticks)
}

/// Computes elapsed timer progress `[0.0, 1.0]` (`0.0` when `duration_ticks <= 0`).
#[must_use]
pub fn timer_compute_progress(duration_ticks: i64, remaining_ticks: i64) -> f64 {
    if duration_ticks <= 0 {
        return 0.0;
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "Timer progress ratio uses standard f64 division"
    )]
    let ratio = (remaining_ticks as f64) / (duration_ticks as f64);
    1.0 - ratio.clamp(0.0, 1.0)
}

/// Clamps a calendar strip day index to `[0, CALENDAR_TOTAL_DAYS - 1]`.
#[must_use]
pub fn calendar_clamp_index(idx: i32) -> i32 {
    idx.clamp(0, CALENDAR_TOTAL_DAYS - 1)
}

/// Computes the nearest centered day index from the horizontal strip offset.
#[must_use]
pub fn calendar_center_index_from_strip_x(strip_x: f64) -> i32 {
    let x = if strip_x.is_finite() { strip_x } else { 0.0 };
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Clamped to [0.0, 10.0] before casting to i32"
    )]
    let idx = ((CALENDAR_CELL_WIDTH - x) / CALENDAR_CELL_WIDTH)
        .round_ties_even()
        .clamp(0.0, f64::from(CALENDAR_TOTAL_DAYS - 1)) as i32;
    idx
}

/// Computes the highlight circle X position for a given centered day index.
#[must_use]
pub fn calendar_highlight_x_for_index(center_idx: i32) -> f64 {
    f64::from(center_idx) * CALENDAR_CELL_WIDTH
        + (CALENDAR_CELL_WIDTH - CALENDAR_HIGHLIGHT_DIAMETER) / 2.0
}

/// Computes the strip X offset that centers `center_idx`.
#[must_use]
pub fn calendar_strip_x_for_index(center_idx: i32) -> f64 {
    CALENDAR_CELL_WIDTH - f64::from(center_idx) * CALENDAR_CELL_WIDTH
}

/// Result of one calendar wheel scroll accumulation step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalendarScrollStep {
    /// Remaining sub-detent wheel delta accumulator.
    pub remaining: f64,
    /// Clamped destination day index.
    pub new_idx: i32,
    /// Starting day index before step.
    pub old_idx: i32,
    /// Number of discrete day detents consumed.
    pub step_count: i32,
}

/// Accumulates mouse wheel delta and steps the calendar day index cleanly.
#[must_use]
pub fn calendar_compute_scroll_step(
    accumulator: f64,
    delta: i32,
    current_center_idx: i32,
) -> CalendarScrollStep {
    let safe_acc = if accumulator.is_finite() {
        accumulator
    } else {
        0.0
    };
    let acc = safe_acc + f64::from(delta);
    let abs_acc = acc.abs();
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Clamped to [0.0, 1000.0] before casting to i32"
    )]
    let raw_steps = (abs_acc / 120.0).clamp(0.0, 1000.0) as i32;
    let step_count = if raw_steps == 0 && abs_acc >= 72.0 {
        1
    } else {
        raw_steps
    };
    if step_count == 0 {
        return CalendarScrollStep {
            remaining: acc,
            new_idx: current_center_idx,
            old_idx: current_center_idx,
            step_count: 0,
        };
    }
    let direction = if acc > 0.0 { -1 } else { 1 };
    let sign = if acc > 0.0 { 1.0 } else { -1.0 };
    CalendarScrollStep {
        remaining: acc - sign * f64::from(step_count) * 120.0,
        new_idx: (current_center_idx + direction * step_count).clamp(0, CALENDAR_TOTAL_DAYS - 1),
        old_idx: current_center_idx,
        step_count,
    }
}

/// A single tick-mark line segment on the analog clock face.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ClockTickSegment {
    /// Inner endpoint X.
    pub x1: f64,
    /// Inner endpoint Y.
    pub y1: f64,
    /// Outer endpoint X.
    pub x2: f64,
    /// Outer endpoint Y.
    pub y2: f64,
    /// True for 5-minute hour marks (`i % 5 == 0`).
    pub is_major: bool,
}

/// Computes the analog clock face radius (`max(0.0, min(w, h) / 2.0 - face_padding)`).
#[must_use]
pub fn analog_clock_calculate_face_radius(width: f64, height: f64, face_padding: f64) -> f64 {
    let min_dim = if width < height { width } else { height };
    (min_dim / 2.0 - face_padding).max(0.0)
}

/// Computes `(hour_angle_deg, minute_angle_deg, second_angle_deg)` for the analog clock hands.
#[must_use]
pub fn analog_clock_compute_hand_angles(
    hour: i32,
    minute: i32,
    second: i32,
    millisecond: i32,
) -> (f64, f64, f64) {
    let seconds = f64::from(second) + f64::from(millisecond) / 1000.0;
    let minutes = f64::from(minute) + seconds / 60.0;
    let hours = f64::from(hour % 12) + minutes / 60.0;
    (hours * 30.0, minutes * 6.0, seconds * 6.0)
}

/// Populates all 60 analog clock tick segments into `out_segments`.
///
/// # Errors
/// Returns `VnCoreError::BufferTooSmall` if `out_segments.len() < 60`.
pub fn analog_clock_compute_ticks(
    center_x: f64,
    center_y: f64,
    radius: f64,
    out_segments: &mut [ClockTickSegment],
) -> Result<usize, VnCoreError> {
    if out_segments.len() < 60 {
        return Err(VnCoreError::BufferTooSmall { required: 60 });
    }
    let outer = radius * 0.97;
    for (i, seg) in out_segments[..60].iter_mut().enumerate() {
        let is_major = i.is_multiple_of(5);
        #[allow(clippy::cast_precision_loss, reason = "Tick index 0..60 fits in f64")]
        let angle = (i as f64) * 6.0 * std::f64::consts::PI / 180.0;
        let (sin_val, cos_val) = angle.sin_cos();
        let inner_len = if is_major {
            radius * 0.86
        } else {
            radius * 0.91
        };
        *seg = ClockTickSegment {
            x1: center_x + sin_val * inner_len,
            y1: center_y - cos_val * inner_len,
            x2: center_x + sin_val * outer,
            y2: center_y - cos_val * outer,
            is_major,
        };
    }
    Ok(60)
}

/// Elastic slider tick & snap metrics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElasticSliderMetrics {
    /// Clamped normalized value `[0.0, 1.0]`.
    pub fraction: f64,
    /// Effective snapping step size.
    pub effective_step: f64,
    /// Number of discrete tick intervals (`>= 1`).
    pub tick_count: i32,
    /// Value snapped to `effective_step` and clamped to `[min_val, max_val]`.
    pub snapped_value: f64,
}

/// Elastic slider indicator geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElasticSliderIndicatorLayout {
    /// Target left X of the indicator pill.
    pub target_left: f64,
    /// Fill bar width in DIPs.
    pub fill_width: f64,
}

/// Input parameters for elastic slider indicator layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElasticSliderLayoutInput {
    /// Current slider value.
    pub value: f64,
    /// Minimum slider value.
    pub min_val: f64,
    /// Maximum slider value.
    pub max_val: f64,
    /// Total control width in DIPs (`> 0`).
    pub width: f64,
    /// Edge padding on left and right in DIPs.
    pub track_edge_pad: f64,
    /// Indicator thumb width in DIPs.
    pub indicator_width: f64,
}

/// Input parameters for elastic slider mouse evaluation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElasticSliderMouseInput {
    /// Cursor X relative to the slider control.
    pub mouse_x: f64,
    /// Total control width in DIPs (`> 0`).
    pub width: f64,
    /// Edge padding on left and right in DIPs.
    pub track_edge_pad: f64,
    /// Minimum slider value.
    pub min_val: f64,
    /// Maximum slider value.
    pub max_val: f64,
    /// Configured tick frequency (`<= 0` selects 20 subdivisions).
    pub tick_freq: f64,
}

/// Output of evaluating mouse drag on the elastic slider.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElasticSliderMouseEval {
    /// Overscroll distance in pixels beyond `[0, usable_width]`.
    pub drag_overflow: f64,
    /// Clamped normalized fraction `[0.0, 1.0]`.
    pub clamped_fraction: f64,
    /// Snapped value within `[min_val, max_val]`.
    pub snapped_value: f64,
    /// Overscroll direction (`-1`, `0`, or `+1`).
    pub overscroll_dir: i32,
}

#[inline]
fn normalized_fraction(value: f64, min_val: f64, max_val: f64) -> f64 {
    if max_val <= min_val {
        return 0.0;
    }
    let raw = (value - min_val) / (max_val - min_val);
    if raw.is_nan() {
        0.0
    } else {
        raw.clamp(0.0, 1.0)
    }
}

#[inline]
fn effective_step(min_val: f64, max_val: f64, tick_freq: f64) -> f64 {
    if tick_freq > 0.0 {
        tick_freq
    } else if max_val > min_val {
        (max_val - min_val) / 20.0
    } else {
        1.0
    }
}

#[inline]
fn snap_and_clamp(value: f64, min_val: f64, max_val: f64, step: f64) -> f64 {
    let snapped = if step > 0.0 {
        ((value - min_val) / step).round() * step + min_val
    } else {
        value
    };
    if min_val <= max_val {
        snapped.clamp(min_val, max_val)
    } else {
        min_val.max(max_val.min(snapped))
    }
}

const MAX_VISUAL_SLIDER_TICKS: i32 = 40;

const fn cap_visual_tick_count(raw: i32) -> i32 {
    if raw <= MAX_VISUAL_SLIDER_TICKS {
        return raw;
    }
    let stride = (raw + MAX_VISUAL_SLIDER_TICKS - 1) / MAX_VISUAL_SLIDER_TICKS;
    let reduced = raw / stride;
    if reduced < 1 { 1 } else { reduced }
}

/// Computes normalized fraction, effective step, tick count, and snapped value for an elastic slider.
#[must_use]
pub fn elastic_slider_compute_metrics(
    value: f64,
    min_val: f64,
    max_val: f64,
    tick_freq: f64,
) -> ElasticSliderMetrics {
    let fraction = normalized_fraction(value, min_val, max_val);
    let step = effective_step(min_val, max_val, tick_freq);
    let mut tick_count = 1i32;
    if max_val > min_val {
        if step <= 0.0 {
            tick_count = 20;
        } else {
            let rounded = ((max_val - min_val) / step).round();
            if rounded >= f64::from(i32::MAX) {
                tick_count = i32::MAX;
            } else {
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "Explicitly checked < i32::MAX"
                )]
                let c = rounded as i32;
                tick_count = cap_visual_tick_count(c.max(1));
            }
        }
    }
    ElasticSliderMetrics {
        fraction,
        effective_step: step,
        tick_count,
        snapped_value: snap_and_clamp(value, min_val, max_val, step),
    }
}

/// Computes indicator thumb position and fill width for an elastic slider.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `width <= 0.0`, `max_val <= min_val`, or `usable_width <= 0.0`.
pub fn elastic_slider_compute_indicator_layout(
    input: &ElasticSliderLayoutInput,
) -> Result<ElasticSliderIndicatorLayout, VnCoreError> {
    if input.width <= 0.0 || input.max_val <= input.min_val {
        return Err(VnCoreError::InvalidArg(
            "invalid slider width or min/max range",
        ));
    }
    let usable = input.width - input.track_edge_pad * 2.0;
    if usable <= 0.0 {
        return Err(VnCoreError::InvalidArg("usable slider width <= 0"));
    }
    let fraction = normalized_fraction(input.value, input.min_val, input.max_val);
    let fill_width = input.width * fraction;
    let center = input.track_edge_pad + fraction * usable;
    Ok(ElasticSliderIndicatorLayout {
        target_left: center - (input.indicator_width * 0.5),
        fill_width,
    })
}

/// Evaluates mouse X drag position on an elastic slider, computing overscroll and snapped value.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `width <= 0.0` or `usable_width <= 0.0`.
pub fn elastic_slider_eval_mouse(
    input: &ElasticSliderMouseInput,
) -> Result<ElasticSliderMouseEval, VnCoreError> {
    let usable_width = input.width - input.track_edge_pad * 2.0;
    if input.width <= 0.0 || usable_width <= 0.0 {
        return Err(VnCoreError::InvalidArg("invalid slider geometry"));
    }

    let mut fraction = (input.mouse_x - input.track_edge_pad) / usable_width;
    let mut drag_overflow = 0.0;
    let mut overscroll_dir = 0;

    if fraction < 0.0 {
        drag_overflow = fraction * usable_width;
        fraction = 0.0;
        overscroll_dir = -1;
    } else if fraction > 1.0 {
        drag_overflow = (fraction - 1.0) * usable_width;
        fraction = 1.0;
        overscroll_dir = 1;
    }

    let raw_value = input.min_val + fraction * (input.max_val - input.min_val);
    let step = effective_step(input.min_val, input.max_val, input.tick_freq);
    Ok(ElasticSliderMouseEval {
        drag_overflow,
        clamped_fraction: fraction,
        snapped_value: snap_and_clamp(raw_value, input.min_val, input.max_val, step),
        overscroll_dir,
    })
}

/// Fills a per-UTF-16-code-unit highlight mask matching all space-separated tokens case-insensitively.
///
/// # Errors
/// Returns `VnCoreError::BufferTooSmall` if `out_mask.len() < text.len()`.
pub fn highlighted_text_fill_mask_utf16(
    text: &[u16],
    query: &[u16],
    out_mask: &mut [u8],
) -> Result<bool, VnCoreError> {
    if out_mask.len() < text.len() {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(text.len()).unwrap_or(u32::MAX),
        });
    }
    out_mask[..text.len()].fill(0);
    if text.is_empty() || query.is_empty() {
        return Ok(false);
    }

    let mut matched = false;
    let mut q_pos = 0usize;
    while q_pos < query.len() {
        let (tok, next_pos) = next_query_token_u16(query, q_pos);
        q_pos = next_pos;
        if !tok.is_empty() && tok.len() <= text.len() {
            matched |= mark_token_matches_u16(text, tok, out_mask);
        }
    }
    Ok(matched)
}

fn next_query_token_u16(query: &[u16], q_pos: usize) -> (&[u16], usize) {
    let mut sep = q_pos;
    while sep < query.len() && query[sep] != u16::from(b' ') {
        sep += 1;
    }
    let mut tok_start = q_pos;
    let mut tok_end = sep;
    while tok_start < tok_end && is_wspace_u16(query[tok_start]) {
        tok_start += 1;
    }
    while tok_end > tok_start && is_wspace_u16(query[tok_end - 1]) {
        tok_end -= 1;
    }
    (&query[tok_start..tok_end], sep + 1)
}

fn mark_token_matches_u16(text: &[u16], tok: &[u16], out_mask: &mut [u8]) -> bool {
    let mut matched = false;
    for match_at in 0..=(text.len() - tok.len()) {
        if eq_ordinal_icase_u16(&text[match_at..match_at + tok.len()], tok) {
            out_mask[match_at..match_at + tok.len()].fill(1);
            matched = true;
        }
    }
    matched
}

/// Fills a per-UTF-16-code-unit highlight mask for UTF-8 `text` and `query`
/// (matching WPF `string` UTF-16 indexing).
///
/// Returns `(matched, utf16_unit_count)`.
///
/// # Errors
/// Returns `VnCoreError::BufferTooSmall` if `out_mask.len() < text.encode_utf16().count()`.
pub fn highlighted_text_fill_mask_utf8(
    text: &str,
    query: &str,
    out_mask: &mut [u8],
) -> Result<(bool, usize), VnCoreError> {
    let text_u16: Vec<u16> = text.encode_utf16().collect();
    let query_u16: Vec<u16> = query.encode_utf16().collect();
    let matched = highlighted_text_fill_mask_utf16(&text_u16, &query_u16, out_mask)?;
    Ok((matched, text_u16.len()))
}

#[inline]
const fn is_wspace_u16(ch: u16) -> bool {
    crate::foundation::markdown::is_utf16_whitespace(ch)
}

#[inline]
fn eq_ordinal_icase_u16(a: &[u16], b: &[u16]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    for (&ca, &cb) in a.iter().zip(b.iter()) {
        if ca == cb {
            continue;
        }
        if ca < 128 && cb < 128 {
            if u8::try_from(ca).ok().map(|x| x.to_ascii_lowercase())
                != u8::try_from(cb).ok().map(|x| x.to_ascii_lowercase())
            {
                return false;
            }
            continue;
        }
        match (char::from_u32(u32::from(ca)), char::from_u32(u32::from(cb))) {
            (Some(xa), Some(xb)) if xa.to_uppercase().eq(xb.to_uppercase()) => {}
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn word_clock_and_timer_and_calendar_edge_cases() {
        let out = word_clock_format_time(&WordClockInput {
            lang: "es",
            hour24: 13,
            minute: 0,
            prefix: "Son las",
            oclock: "en punto",
        });
        assert_eq!(out, "Es la\nuna\nen punto");

        assert_eq!(timer_parse_custom_time("1h 30m 15s"), Some(54_150_000_000));
        assert_eq!(timer_parse_custom_time("1:60"), None);
        assert_eq!(timer_parse_custom_time("1.m"), None);
        assert_eq!(timer_parse_custom_time("-5"), None);

        assert_eq!(calendar_clamp_index(-5), 0);
        assert_eq!(calendar_clamp_index(99), 10);
        assert_eq!(calendar_center_index_from_strip_x(f64::NAN), 1);

        let mut segs = [ClockTickSegment::default(); 60];
        assert_eq!(
            analog_clock_compute_ticks(50.0, 50.0, 40.0, &mut segs).unwrap(),
            60
        );
        assert_eq!(segs.iter().filter(|s| s.is_major).count(), 12);
    }

    const WORD_CLOCK_LOCALE_CASES: [(&str, i32, i32, &str, &str, &str); 13] = [
        ("zh", 11, 25, "现在是", "点整", "现在是\n十一点\n二十五分"),
        ("zh", 14, 0, "现在是", "点整", "现在是\n两点整"),
        (
            "ko",
            11,
            25,
            "현재 시각은",
            "정각",
            "현재 시각은\n열한시\n이십오분",
        ),
        (
            "ko",
            12,
            0,
            "현재 시각은",
            "정각",
            "현재 시각은\n열두시\n정각",
        ),
        (
            "ar",
            12,
            25,
            "الساعة الآن",
            "تماماً",
            "الساعة الآن\nالثانية عشرة\nوخمس وعشرون",
        ),
        (
            "ar",
            1,
            0,
            "الساعة الآن",
            "تماماً",
            "الساعة الآن\nالواحدة\nتماماً",
        ),
        (
            "id",
            11,
            25,
            "Pukul",
            "tepat",
            "Pukul\nsebelas\nlewat dua puluh lima",
        ),
        ("it", 13, 0, "Sono le", "in punto", "È l'\nuna\nin punto"),
        ("pt", 14, 15, "São", "horas", "São\nduas\ne quinze"),
        (
            "nl",
            11,
            22,
            "Het is",
            "uur",
            "Het is\nelf uur\ntweeëntwintig",
        ),
        ("tr", 11, 25, "Saat", "", "Saat\non bir\nyirmi beş"),
        (
            "ru",
            13,
            21,
            "Сейчас",
            "ровно",
            "Сейчас\nчас\nдвадцать одна",
        ),
        (
            "pl",
            11,
            25,
            "Jest godzina",
            "",
            "Jest godzina\njedenasta\ndwadzieścia pięć",
        ),
    ];

    #[test]
    fn word_clock_formats_all_additional_supported_locales_without_english() {
        for (lang, hour24, minute, prefix, oclock, expected) in WORD_CLOCK_LOCALE_CASES {
            let actual = word_clock_format_time(&WordClockInput {
                lang,
                hour24,
                minute,
                prefix,
                oclock,
            });
            assert_eq!(actual, expected, "locale {lang}");
        }
    }

    #[test]
    fn elastic_slider_aligns_indicator_with_usable_track_and_caps_visual_ticks() {
        let layout = elastic_slider_compute_indicator_layout(&ElasticSliderLayoutInput {
            value: 25.0,
            min_val: 0.0,
            max_val: 100.0,
            width: 300.0,
            track_edge_pad: 10.0,
            indicator_width: 4.0,
        })
        .unwrap();
        // Usable width is 280; 25% maps to x = 10 + 70 = 80, target_left = 78.
        assert!((layout.target_left - 78.0).abs() < 1e-9);
        assert!((layout.fill_width - 75.0).abs() < 1e-9);

        let high = elastic_slider_compute_metrics(150.0, 0.0, 300.0, 1.0);
        assert!(high.tick_count <= MAX_VISUAL_SLIDER_TICKS);
        assert!(high.tick_count >= 20);
        let normal = elastic_slider_compute_metrics(5.0, 0.0, 10.0, 1.0);
        assert_eq!(normal.tick_count, 10);
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn calendar_strip_roundtrips_indices(idx in 0i32..11) {
            let x = calendar_strip_x_for_index(idx);
            prop_assert_eq!(calendar_center_index_from_strip_x(x), idx);
        }

        #[test]
        fn timer_progress_always_bounded(dur in -1000i64..100_000, rem in -1000i64..100_000) {
            let p = timer_compute_progress(dur, rem);
            prop_assert!(p.is_finite());
            prop_assert!((0.0..=1.0).contains(&p));
        }
    }
}
