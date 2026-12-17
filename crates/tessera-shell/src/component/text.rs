use std::borrow::Cow;

use optics_ui::Frame;
use tessera_desktop::window::Window;

/// Client-supplied breadcrumbs for both window pickers. Malformed parent
/// chains terminate at the first repeated id.
pub fn window_title<'a>(
    window: &'a Window,
    windows: &'a [Window],
    fallback: &'a str,
) -> Cow<'a, str> {
    let mut chain = Vec::new();
    let mut current = window;
    loop {
        let title = current
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                current
                    .app_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(fallback);
        if chain.is_empty() && current.parent_id.is_none() && !window.suspended_by_modal {
            return Cow::Borrowed(title);
        }
        chain.push((current.id, title));
        let Some(pid) = current.parent_id else { break };
        if chain.len() >= 11 || chain.iter().any(|(id, _)| *id == pid) {
            break;
        }
        let Some(parent) = windows.iter().find(|w| w.id == pid) else {
            break;
        };
        current = parent;
    }
    let mut result = chain
        .into_iter()
        .rev()
        .map(|(_, title)| title)
        .collect::<Vec<_>>()
        .join(" › ");
    if window.suspended_by_modal {
        result.push_str(" ⧗");
    }
    Cow::Owned(result)
}

const ELLIPSIS: &str = "…";

/// Truncate user-facing copy at a Unicode scalar boundary and reserve the
/// final slot for an ellipsis.
pub fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut value: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    value.push('…');
    value
}

/// Fit a single line of user-facing text inside `max_width` logical pixels.
///
/// optics-ui uses proportional fonts, so a character-count limit cannot reliably
/// keep CJK text, wide glyphs, and mixed scripts inside the same rectangle.
/// This helper shapes the text with the active frame font and replaces the
/// longest overflowing suffix with an ellipsis. If the available width cannot
/// fit even the ellipsis, it returns an empty string rather than overflowing.
pub fn ellipsize(frame: &Frame, text: &str, size: f32, max_width: f32) -> String {
    fit_line(frame, text, size, max_width).0.into_owned()
}

/// Keep the measured advance with its exact text for centered captions.
/// Both are frame-local so a font or scale change needs no invalidation.
pub(crate) fn fit_line<'a>(
    frame: &Frame,
    text: &'a str,
    size: f32,
    max_width: f32,
) -> (Cow<'a, str>, f32) {
    fit_measured(text, max_width, |line| frame.measure_text(line, size).width)
}

fn fit_measured(
    text: &str,
    max_width: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> (Cow<'_, str>, f32) {
    if text.is_empty() || max_width.is_nan() || max_width <= 0.0 {
        return (Cow::Borrowed(""), 0.0);
    }
    let width = measure(text);
    if width <= max_width {
        return (Cow::Borrowed(text), width);
    }
    let mut best = (Cow::Borrowed(ELLIPSIS), measure(ELLIPSIS));
    if best.1 > max_width {
        return (Cow::Borrowed(""), 0.0);
    }

    // Prefix zero is already measured. Keep the last successful probe so
    // neither the search nor the caller needs to shape it again.
    let boundaries: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
    let mut low = 1;
    let mut high = boundaries.len();
    while low < high {
        let middle = low + (high - low) / 2;
        let candidate = format!("{}…", &text[..boundaries[middle]]);
        let width = measure(&candidate);
        if width <= max_width {
            best = (Cow::Owned(candidate), width);
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use optics_ui::{Input, Ui};

    #[test]
    fn plain_titles_borrow_the_current_window_or_localized_fallback() {
        let mut window = Window {
            title: Some("   ".into()),
            app_id: Some(" Editor ".into()),
            ..Default::default()
        };
        assert!(matches!(
            window_title(&window, &[], ""),
            Cow::Borrowed("Editor")
        ));
        window.app_id = None;
        assert!(matches!(
            window_title(&window, &[], "无标题"),
            Cow::Borrowed("无标题")
        ));
        window.title = Some("Updated".into());
        window.suspended_by_modal = true;
        assert_eq!(window_title(&window, &[], ""), "Updated ⧗");
    }

    #[test]
    fn caption_reuses_the_winning_measurement() {
        let mut probes = std::collections::HashSet::new();
        let (label, advance) = fit_measured("桌面 overview", 4.5, |line| {
            assert!(probes.insert(line.to_string()), "duplicate probe {line}");
            line.chars().count() as f32
        });
        assert_eq!(label, "桌面 …");
        assert_eq!(advance, 4.0);

        let (label, advance) = fit_measured("Editor", 60.0, |_| 60.0);
        assert!(matches!(label, Cow::Borrowed("Editor")));
        assert_eq!(advance, 60.0);
    }

    #[test]
    fn caption_width_matches_the_active_font_at_every_cut() {
        let mut ui = Ui::headless().unwrap();
        ui.frame(&Input::new((800.0, 600.0), 1.0 / 60.0), |frame| {
            for title in ["", "W", "窗口…", "Editor › ملف", "A · 只读镜像"] {
                for limit in 0..120 {
                    let (label, width) = fit_line(frame, title, 14.0, limit as f32);
                    assert!(width <= limit as f32);
                    assert_eq!(width, frame.measure_text(&label, 14.0).width);
                }
            }
        });
    }

    #[test]
    fn truncation_is_unicode_safe_and_bounded() {
        assert_eq!(truncate("Fuji connected", 20), "Fuji connected");
        assert_eq!(truncate("真实通知已经联通", 6), "真实通知已…");
        assert_eq!(truncate("窗口操作", 3), "窗口…");
    }

    #[test]
    fn ellipsis_uses_measured_width_and_never_overflows() {
        let mut ui = Ui::headless().expect("create headless Optics UI context");
        let input = Input::new((800.0, 600.0), 1.0 / 60.0);

        ui.frame(&input, |frame| {
            let text = "A very long 窗口 title with wide glyphs";
            let size = 14.0;
            let full_width = frame.measure_text(text, size).width;
            let max_width = full_width * 0.5;
            let fitted = ellipsize(frame, text, size, max_width);

            assert!(fitted.ends_with(ELLIPSIS));
            assert!(frame.measure_text(&fitted, size).width <= max_width);
            assert!(fitted.is_char_boundary(fitted.len()));
            assert_eq!(ellipsize(frame, "Short", size, full_width), "Short");

            let ellipsis_width = frame.measure_text(ELLIPSIS, size).width;
            assert_eq!(
                ellipsize(frame, text, size, ellipsis_width * 0.5),
                "",
                "a constraint narrower than the ellipsis must still be honored"
            );
        });
    }
}
