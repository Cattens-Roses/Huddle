//! Local spelling suggestions. Text is never sent to a remote service.
use gpui::{Hsla, TextRun, UnderlineStyle, px};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug)]
pub(super) struct Issue {
    pub range: Range<usize>,
    pub word: String,
    pub suggestions: Vec<String>,
}
#[derive(Default)]
pub(super) struct Result {
    pub available: bool,
    pub issues: Vec<Issue>,
}
fn words(text: &str) -> Vec<(Range<usize>, &str)> {
    let mut result = Vec::new();
    let mut code = false;
    let mut offset = 0;
    for token in text.split_inclusive(char::is_whitespace) {
        let skip = code
            || token.contains('`')
            || token.contains("://")
            || token.contains('@')
            || token.starts_with('#')
            || token.starts_with('/')
            || token.starts_with("www.")
            || token.starts_with("matrix:")
            || token.contains("matrix.to/");
        if token.bytes().filter(|byte| *byte == b'`').count() % 2 == 1 {
            code = !code;
        }
        if !skip {
            for (at, word) in token.unicode_word_indices() {
                if word.chars().count() > 1
                    && word
                        .chars()
                        .all(|c| c.is_alphabetic() || c == '\'' || c == '’')
                    && !word.chars().all(char::is_uppercase)
                {
                    result.push((offset + at..offset + at + word.len(), word));
                    if result.len() >= 400 {
                        return result;
                    }
                }
            }
        }
        offset += token.len();
    }
    result
}

#[cfg(windows)]
pub(super) fn check(text: &str) -> Result {
    use windows::{
        Win32::{
            Globalization::{GetUserDefaultLocaleName, ISpellCheckerFactory, SpellCheckerFactory},
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
        },
        core::{HSTRING, PWSTR},
    };
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }
    // All COM objects are created, used and released on this background thread.
    let _apartment = Apartment(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
    let Ok(factory): windows::core::Result<ISpellCheckerFactory> =
        (unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) })
    else {
        return Result::default();
    };
    let mut locale = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(&mut locale) };
    let locale = String::from_utf16_lossy(&locale[..(len.max(1) as usize - 1)]);
    let mut languages = vec![locale, "pl-PL".into(), "en-US".into()];
    languages.dedup();
    let checkers = languages
        .into_iter()
        .filter_map(|language| {
            let language = HSTRING::from(language);
            if unsafe { factory.IsSupported(&language) }.is_ok_and(|supported| supported.as_bool())
            {
                unsafe { factory.CreateSpellChecker(&language) }.ok()
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    if checkers.is_empty() {
        return Result::default();
    }
    let mut issues = Vec::new();
    for (range, word) in words(text) {
        let value = HSTRING::from(word);
        let mut misspelled = true;
        for checker in &checkers {
            let Ok(errors) = (unsafe { checker.Check(&value) }) else {
                misspelled = false;
                break;
            };
            let mut error = None;
            let status = unsafe { errors.Next(&mut error) };
            if status.is_err() || error.is_none() {
                misspelled = false;
                break;
            }
        }
        if !misspelled {
            continue;
        }
        let mut suggestions = Vec::new();
        for checker in &checkers {
            let Ok(values) = (unsafe { checker.Suggest(&value) }) else {
                continue;
            };
            for _ in 0..5 {
                let mut value = [PWSTR::null()];
                let mut fetched = 0;
                let status = unsafe { values.Next(&mut value, Some(&mut fetched)) };
                if fetched == 0 {
                    break;
                }
                let suggestion = unsafe { value[0].to_string() }.ok();
                unsafe {
                    CoTaskMemFree(Some(value[0].0.cast()));
                }
                if let Some(suggestion) = suggestion {
                    if !suggestions.contains(&suggestion) {
                        suggestions.push(suggestion);
                    }
                }
                if status.is_err() || suggestions.len() >= 5 {
                    break;
                }
            }
            if suggestions.len() >= 5 {
                break;
            }
        }
        issues.push(Issue {
            range,
            word: word.into(),
            suggestions,
        });
        if issues.len() >= 32 {
            break;
        }
    }
    Result {
        available: true,
        issues,
    }
}
#[cfg(not(windows))]
pub(super) fn check(_: &str) -> Result {
    Result::default()
}

pub(super) fn underline(mut runs: Vec<TextRun>, issues: &[Issue], color: Hsla) -> Vec<TextRun> {
    for issue in issues {
        let mut offset = 0;
        let mut next = Vec::new();
        for run in runs {
            let end = offset + run.len;
            let start = issue.range.start.max(offset).min(end);
            let stop = issue.range.end.max(start).min(end);
            if offset < start {
                next.push(TextRun {
                    len: start - offset,
                    ..run.clone()
                });
            }
            if start < stop {
                next.push(TextRun {
                    len: stop - start,
                    underline: Some(UnderlineStyle {
                        color: Some(color),
                        thickness: px(1.),
                        wavy: true,
                    }),
                    ..run.clone()
                });
            }
            if stop < end {
                next.push(TextRun {
                    len: end - stop,
                    ..run
                });
            }
            offset = end;
        }
        runs = next;
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn words_use_utf8_offsets_and_skip_code_links_and_matrix_mentions() {
        let text = "Cześć hello https://example.org @tester:example.org `wrong word`\n```rust\nspeling\n```\nżółw 123 ABC";
        let found = words(text);
        assert_eq!(
            found.iter().map(|(_, word)| *word).collect::<Vec<_>>(),
            vec!["Cześć", "hello", "żółw"]
        );
        for (range, word) in found {
            assert_eq!(&text[range], word);
        }
    }
    #[test]
    fn wavy_underlines_preserve_run_lengths_and_other_styles() {
        let run = TextRun {
            len: 12,
            font: gpui::Font::default(),
            color: gpui::hsla(0., 0., 1., 1.),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let issues = vec![Issue {
            range: 2..6,
            word: "test".into(),
            suggestions: vec![],
        }];
        let result = underline(vec![run.clone()], &issues, gpui::hsla(0., 1., 0.5, 1.));
        assert_eq!(
            result.iter().map(|run| run.len).collect::<Vec<_>>(),
            vec![2, 4, 6]
        );
        assert!(result[0].underline.is_none());
        assert!(result[1].underline.unwrap().wavy);
        assert_eq!(result[1].font, run.font);
        assert_eq!(result[1].color, run.color);
    }
    #[cfg(windows)]
    #[test]
    fn windows_spelling_provider_returns_safe_local_corrections() {
        let text = "qzxqzxqz";
        let result = check(text);
        if result.available {
            assert!(!result.issues.is_empty());
            for issue in result.issues {
                assert_eq!(&text[issue.range], issue.word);
            }
        }
    }
}
