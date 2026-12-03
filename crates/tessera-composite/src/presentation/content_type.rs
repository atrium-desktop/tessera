//! Per-output content type resolution (ADR-0271).
//!
//! An output presents a declared content type only while one client owns it:
//! the topmost fullscreen window covering the whole output. A desktop of
//! ordinary windows is "none", whatever those windows declare. The rule
//! deliberately ignores the direct-scanout decision, which flips whenever the
//! cursor or chrome appears; the connector property it drives can cost a
//! modeset, so its input must be stable.

use tessera_desktop::window::Window;
use tessera_primitives::{ContentType, Rect};

fn covers(window: &Window, output: Rect) -> bool {
    let rect = Rect {
        origin: window.position,
        size: window.size,
    };
    rect.origin.x <= output.origin.x
        && rect.origin.y <= output.origin.y
        && rect.origin.x.saturating_add(rect.size.w)
            >= output.origin.x.saturating_add(output.size.w)
        && rect.origin.y.saturating_add(rect.size.h)
            >= output.origin.y.saturating_add(output.size.h)
}

/// The topmost non-minimized fullscreen window covering all of `output`,
/// if one owns it. `windows` is in stacking order, bottom to top.
pub fn output_fullscreen_owner(output: Rect, windows: &[Window]) -> Option<&Window> {
    windows
        .iter()
        .rev()
        .find(|window| window.state.fullscreen && !window.minimized && covers(window, output))
}

/// The content type `output` presents. `windows` is in stacking order,
/// bottom to top.
pub fn output_content_type(output: Rect, windows: &[Window]) -> ContentType {
    output_fullscreen_owner(output, windows).map_or(ContentType::None, |window| window.content_type)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_desktop::window::WindowId;
    use tessera_primitives::{Point, Size};

    fn window(id: u64, x: i32, w: i32, fullscreen: bool, content_type: ContentType) -> Window {
        let mut window = Window {
            id: WindowId(id),
            position: Point { x, y: 0 },
            size: Size { w, h: 1080 },
            content_type,
            ..Default::default()
        };
        window.state.fullscreen = fullscreen;
        window
    }

    const OUTPUT: Rect = Rect {
        origin: Point { x: 0, y: 0 },
        size: Size { w: 1920, h: 1080 },
    };

    #[test]
    fn test_inv_arch_166_only_a_fullscreen_owner_sets_the_output_content_type() {
        // A video in an ordinary window does not make the desktop "cinema".
        let windowed = [window(1, 100, 800, false, ContentType::Video)];
        assert_eq!(output_content_type(OUTPUT, &windowed), ContentType::None);

        let fullscreen = [
            window(1, 100, 800, false, ContentType::Photo),
            window(2, 0, 1920, true, ContentType::Game),
        ];
        assert_eq!(output_content_type(OUTPUT, &fullscreen), ContentType::Game);

        // A small dialog above the fullscreen game does not change ownership.
        let with_dialog = [
            window(2, 0, 1920, true, ContentType::Game),
            window(3, 600, 400, false, ContentType::None),
        ];
        assert_eq!(output_content_type(OUTPUT, &with_dialog), ContentType::Game);
    }

    #[test]
    fn fullscreen_windows_on_other_outputs_or_minimized_do_not_count() {
        let elsewhere = [window(2, 1920, 1920, true, ContentType::Video)];
        assert_eq!(output_content_type(OUTPUT, &elsewhere), ContentType::None);

        let mut minimized = window(2, 0, 1920, true, ContentType::Video);
        minimized.minimized = true;
        assert_eq!(output_content_type(OUTPUT, &[minimized]), ContentType::None);
    }
}
