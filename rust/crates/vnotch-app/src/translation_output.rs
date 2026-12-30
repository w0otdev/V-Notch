use super::TranslationOutput;
use crate::translation_models::backend::Answer;
use std::time::Instant;
use vnotch_core::translation as tr;

impl TranslationOutput {
    pub(super) fn relocalize(&mut self) {
        if self.panel.status_key.is_some() {
            self.panel.relocalize_status(&self.locale);
        } else if self.request_state.active.is_some() {
            self.update_timeout();
        } else if let Some(answer) = &self.panel.answer {
            let status = self.notes(answer).join(" · ");
            self.panel.status = status;
        }
    }

    pub(super) fn reformat_output(&mut self) {
        if let Some(answer) = self.panel.answer.clone()
            && answer.conversion.is_none()
        {
            self.panel.output = self.formatted(answer.text, false);
            self.panel.reveals.clear();
            self.panel.reveal_time = 1.;
            self.panel.selection = None;
        }
    }

    pub(super) fn notes(&self, answer: &Answer) -> Vec<String> {
        let loc = |key: &str| self.locale.get(key);
        let mut notes = Vec::new();
        if answer.summary {
            notes.push(loc("translation.summaryReady"));
        }
        if !answer.preserved.dates {
            notes.push(loc("translation.checkDates"));
        } else if !answer.preserved.literals {
            notes.push(loc("translation.checkFacts"));
        }
        if answer.fallback {
            notes.push(loc("translation.cpuFallback"));
        }
        if let Some(c) = &answer.conversion {
            notes.push(c.rate.as_ref().map_or_else(
                || loc("translation.currencySame"),
                |r| {
                    loc("translation.currencyRate")
                        .replace("{0}", &r.date)
                        .replace("{1}", &r.base)
                        .replace("{2}", r.rate.get())
                        .replace("{3}", &r.quote)
                },
            ));
            if c.cached {
                notes.push(loc("translation.currencyCached"));
            }
            if c.assumed {
                notes.push(loc("translation.currencyAssumed").replace("{0}", &c.source));
            }
        }
        notes
    }

    pub(super) fn finish(&mut self, answer: Answer, now: Instant) {
        let notes = self.notes(&answer);
        if answer.conversion.is_none() {
            self.panel.input.currencies = None;
            if !answer.summary && !answer.truncated {
                self.request_state.summary = Some(answer.clone());
            }
        }
        self.panel.activity.busy = false;
        self.panel.status = notes.join(" · ");
        self.panel.status_key = None;
        let text = if answer.conversion.is_none() {
            self.formatted(answer.text.clone(), false)
        } else {
            answer.text.clone()
        };
        self.panel.scroll = 0.;
        self.motion.reveal_text(&mut self.panel, text, now);
        self.panel.answer = Some(answer);
    }

    pub(super) fn formatted(&self, text: String, preview: bool) -> String {
        if !self.data.format_translation_text {
            return text;
        }
        if tr::structured::has_markdown(&text) {
            return crate::translation_models::view::markdown_text(&text, preview).unwrap_or_else(
                |_| {
                    crate::media::report(format_args!("Translation: invalid markdown layout"));
                    text
                },
            );
        }
        if preview {
            text
        } else {
            tr::format_text(&text)
        }
    }
}
