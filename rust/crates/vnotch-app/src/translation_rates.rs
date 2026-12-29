//! Currency consent and transport. Only M11's validated ISO pair URL leaves this process.
use super::backend::{Answer, Update, Work};
use crate::Result;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use vnotch_core::translation::{
    self as tr,
    currency_rates::{Rate, RateRequest},
};
use vnotch_rust::exports::m11::rates_abi::RateStore;
use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SINTLSYMBOL};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

#[derive(Default)]
pub(super) struct Rates(Option<RateStore>);

#[derive(Clone)]
pub struct Conversion {
    pub amount: String,
    pub source: String,
    pub target: String,
    pub rate: Option<Rate>,
    pub cached: bool,
    pub assumed: bool,
}

fn local_dollar() -> String {
    let mut buffer = [0u16; 4];
    // SAFETY: Null requests the user's locale. An ISO code plus NUL fits in four units.
    let len =
        unsafe { GetLocaleInfoEx(std::ptr::null(), LOCALE_SINTLSYMBOL, buffer.as_mut_ptr(), 4) };
    if len != 4 {
        return String::new();
    }
    let code = String::from_utf16_lossy(&buffer[..3]);
    match code.as_str() {
        "USD" | "CAD" | "AUD" | "NZD" | "HKD" | "SGD" => code,
        _ => String::new(),
    }
}

fn target_currency<'a>(work: &'a Work, answer: &Answer) -> &'a str {
    let raw = match work.input.currencies.as_ref() {
        Some((_, to)) => to.as_str(),
        None => work.settings.translation_target_currency.as_str(),
    };
    if raw == "auto" {
        tr::currency_for_language(&answer.target).unwrap_or("")
    } else {
        raw
    }
}

fn build_conversion_answer(
    answer: &Answer,
    request: RateRequest,
    reply: tr::currency_rates::RateReply,
    (amount, language, assumed): (String, &str, bool),
) -> Answer {
    let mut result = answer.clone();
    result.text = format!(
        "{}{} {}",
        if reply.rate.is_some() { "≈ " } else { "" },
        display_amount(&amount, &request.target, language),
        request.target
    );
    result.conversion = Some(Conversion {
        amount,
        source: request.source,
        target: request.target,
        rate: reply.rate,
        cached: reply.cached,
        assumed,
    });
    result
}

impl Rates {
    fn selected(work: &Work, answer: &Answer) -> Result<Option<(tr::ParsedSelectedPrice, String)>> {
        let source = &answer.source;
        let region = local_dollar();
        let text = &answer.text;
        if tr::has_conflicting_currency(text, source, &region) {
            return Err("translation.currencyAmbiguous".into());
        }
        let overrides = work.input.currencies.as_ref();
        let target = target_currency(work, answer);
        let currency = overrides.map_or("", |pair| pair.0.as_str());
        let Some(price) = tr::try_parse_selected_price(text, source, &region, currency) else {
            if tr::try_parse_selected_price(text, source, &region, "USD").is_some() {
                work.ticket
                    .emit(Update::Currencies(String::new(), target.into()));
                return Err("translation.currencyChooseSource".into());
            }
            return Ok(None);
        };
        if target.is_empty() {
            if overrides.is_some() {
                work.ticket
                    .emit(Update::Currencies(price.currency, String::new()));
                return Err("translation.currencyChoose".into());
            }
            return Ok(None);
        }
        Ok(Some((price, target.to_owned())))
    }

    fn resolve(
        &mut self,
        profile: &Path,
        work: &Work,
        mut request: RateRequest,
    ) -> Result<(RateRequest, tr::currency_rates::RateReply)> {
        let store = self
            .0
            .get_or_insert_with(|| RateStore::new(profile.join("currency-rates")));
        let mut reply = store.resolve(&request);
        if let Some(url) = reply.url.take()
            && request.allowed
            && work.ticket.active()
        {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            request.body = runtime.block_on(fetch(&url, work));
            if !work.ticket.active() {
                return Err("translation.cancelled".into());
            }
            request.completed = true;
            reply = store.resolve(&request);
        }
        if let Some(key) = reply.error {
            return Err(key.into());
        }
        Ok((request, reply))
    }

    fn today() -> String {
        let mut time = windows_sys::Win32::Foundation::SYSTEMTIME::default();
        // SAFETY: The system writes to this local SYSTEMTIME only during the call.
        unsafe { GetLocalTime(&raw mut time) };
        format!("{:04}-{:02}-{:02}", time.wYear, time.wMonth, time.wDay)
    }

    fn make_request(
        price: &tr::ParsedSelectedPrice,
        target: &str,
        settings: &vnotch_core::settings::NotchSettings,
    ) -> Result<RateRequest> {
        Ok(RateRequest {
            amount: price.amount.clone(),
            source: price.currency.clone(),
            target: target.to_owned(),
            today: Self::today(),
            now: i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?,
            allowed: settings.enable_currency_conversion && !settings.enable_local_only_mode,
            completed: false,
            body: None,
        })
    }

    pub(super) fn convert(
        &mut self,
        profile: &Path,
        work: &Work,
        answer: &Answer,
    ) -> Result<Option<Answer>> {
        let settings = &work.settings;
        let Some((price, target)) = Self::selected(work, answer)? else {
            return Ok(None);
        };
        work.ticket
            .emit(Update::Stage("translation.currencyWorking"));
        let request = Self::make_request(&price, &target, settings)?;
        let (request, reply) = match self.resolve(profile, work, request) {
            Ok(resolved) => resolved,
            Err(err) => {
                work.ticket.emit(Update::Currencies(price.currency, target));
                return Err(err);
            }
        };
        let Some(amount) = reply.amount.clone() else {
            work.ticket
                .emit(Update::Currencies(request.source, request.target));
            return Err("translation.currencyUnavailable".into());
        };
        work.ticket.emit(Update::Currencies(
            request.source.clone(),
            request.target.clone(),
        ));
        Ok(Some(build_conversion_answer(
            answer,
            request,
            reply,
            (amount, &settings.language, price.assumed_currency),
        )))
    }
}

async fn fetch(url: &str, work: &Work) -> Option<String> {
    let download = async {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .build()
            .ok()?;
        let mut response = client.get(url).send().await.ok()?.error_for_status().ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > 16384 {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        String::from_utf8(bytes).ok()
    };
    tokio::pin!(download);
    while work.ticket.active() {
        tokio::select! {
            body=&mut download=>return body,
            ()=tokio::time::sleep(Duration::from_millis(40))=>{}
        }
    }
    None
}

fn display_amount(amount: &str, target: &str, locale: &str) -> String {
    let (whole, fraction) = amount.split_once('.').unwrap_or((amount, ""));
    let (group, point) = match locale {
        "de" | "es" | "id" | "it" | "nl" | "pt" | "tr" | "vi" => ('.', ','),
        "fr" => (' ', ','),
        "pl" | "ru" => (' ', ','),
        _ => (',', '.'),
    };
    let mut out = String::new();
    for (index, ch) in whole.char_indices() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) && !out.ends_with('-') {
            out.push(group);
        }
        out.push(ch);
    }
    let digits = tr::decimal_places(target).max(0).unsigned_abs() as usize;
    if digits > 0 {
        out.push(point);
        out.extend(fraction.chars().chain(std::iter::repeat('0')).take(digits));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::backend::Input;
    use super::*;
    use crossbeam_channel::bounded;
    use vnotch_core::settings::NotchSettings;

    fn test_work(
        settings: NotchSettings,
        input: Input,
    ) -> (Work, crossbeam_channel::Receiver<(u64, Update)>) {
        let (tx, rx) = bounded(16);
        let work = Work::for_test(settings, input, tx);
        (work, rx)
    }

    #[test]
    fn price_display_keeps_exact_decimal_digits() {
        assert_eq!(display_amount("12000.9", "USD", "en"), "12,000.90");
        assert_eq!(display_amount("125000", "VND", "vi"), "125.000");
    }

    #[test]
    fn empty_auto_target_falls_back_without_emitting_currency_mode() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("VNotch-RatesNoEmit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = NotchSettings {
            enable_local_only_mode: true,
            enable_currency_conversion: true,
            translation_target_currency: String::new(),
            ..Default::default()
        };
        let (work, rx) = test_work(settings, Input::text("15 EUR"));
        let answer = Answer::new("15 EUR".into(), "en", "vi");
        let mut rates = Rates::default();
        assert!(rates.convert(&dir, &work, &answer)?.is_none());
        assert!(rx.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn unavailable_rate_returns_error_instead_of_falling_through_to_llm() {
        let dir = std::env::temp_dir().join(format!("VNotch-RatesErr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = NotchSettings {
            enable_local_only_mode: true,
            enable_currency_conversion: true,
            translation_target_currency: "USD".into(),
            ..Default::default()
        };
        let (work, rx) = test_work(settings, Input::text("15 EUR"));
        let answer = Answer::new("15 EUR".into(), "en", "vi");
        let mut rates = Rates::default();
        let err = rates.convert(&dir, &work, &answer).err().unwrap();
        assert_eq!(err.to_string(), "translation.currencyUnavailable");
        let events: Vec<_> = rx.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|(_, e)| matches!(e, Update::Currencies(s, t) if s == "EUR" && t == "USD"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
