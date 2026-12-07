//! The kit's controls: optics-ui widgets and patterns, themed from the
//! Settings tokens, with three guarantees.
//!
//! - **A real disabled state.** A control that cannot act right now stays
//!   visible and dimmed instead of disappearing, so a page's shape never
//!   depends on the hardware behind it.
//! - **An accessible name.** Controls carry no visible label of their own
//!   (the row they sit in does), so each one is named after its row through
//!   `optics_ui_a11y`, with the row's subtitle as its description.
//! - **Text-scale geometry.** Heights and widths that hold text grow with the
//!   accessibility text scale ([`Kit::scaled`]); optics-ui scales the text but
//!   deliberately not explicit geometry.

use std::ffi::CString;

use optics_ui::patterns::SegmentedControl;
use optics_ui::sys;
use optics_ui::{ButtonVariant, Frame, Style, TextBuf, TextEditOpts};

use super::Kit;

/// A NUL-free C string. The kit's ids and localized labels never contain
/// interior NULs; one that did is truncated there rather than panicking in
/// the frame build.
fn c_string(text: &str) -> CString {
    let end = text.find('\0').unwrap_or(text.len());
    CString::new(&text[..end]).unwrap_or_default()
}

/// A label that is only an id: nothing visible, a stable identity.
fn hidden_label(id: &str) -> CString {
    c_string(&format!("##{id}"))
}

/// Name (and describe) the widget that was just built for assistive
/// technology. `value` is the current reading, when it is not already the
/// widget's own value.
pub(crate) fn describe(f: &mut Frame, name: &str, description: Option<&str>, value: Option<&str>) {
    let name = c_string(name);
    let description = description.filter(|text| !text.is_empty()).map(c_string);
    let value = value.map(c_string);
    let desc = sys::optics_ui_a11y_desc {
        role: sys::optics_ui_role::OPTICS_UI_ROLE_NONE,
        name: name.as_ptr(),
        value: value
            .as_ref()
            .map_or(std::ptr::null(), |value| value.as_ptr()),
        flags: 0,
        description: description
            .as_ref()
            .map_or(std::ptr::null(), |description| description.as_ptr()),
    };
    // SAFETY: the frame's ui is live for the build; optics-ui copies every
    // string into its frame arena before returning.
    unsafe { sys::optics_ui_a11y(f.as_raw(), &desc) };
}

/// The accessible identity of a control: its row's title and subtitle.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Name<'a> {
    pub title: &'a str,
    pub description: Option<&'a str>,
}

/// A switch with no visible label.
///
/// The stock skin paints the knob in the foreground color and the off track
/// in the surrounding surface, which in the light scheme gives a dark knob on
/// a near-white track. A switch here always has a white knob on a track deep
/// enough to hold it.
pub(crate) fn switch(
    f: &mut Frame,
    kit: &Kit,
    id: &str,
    name: Name<'_>,
    value: &mut bool,
    disabled: bool,
) -> bool {
    let p = kit.palette;
    f.push_style(
        Style::new()
            .with_fg(p.on_tint)
            .with_bg(p.switch_track)
            .with_bg_hover(p.switch_track_hover),
    );
    let label = hidden_label(id);
    let before = *value;
    let opts = sys::optics_ui_checkbox_opts {
        box_: sys::optics_ui_box {
            disabled,
            ..Default::default()
        },
        label: label.as_ptr(),
        value: std::ptr::from_mut(value),
        appearance: sys::optics_ui_checkbox_appearance::OPTICS_UI_CHECKBOX_SWITCH,
    };
    // SAFETY: the frame's ui is live for the build, `label` outlives the
    // call, and `value` is a valid exclusive pointer for its duration.
    let changed = unsafe { sys::optics_ui_checkbox(f.as_raw(), &opts).changed };
    describe(f, name.title, name.description, None);
    f.pop_style();
    if disabled {
        *value = before;
        return false;
    }
    changed
}

/// A horizontal slider over `range`, read out as `value_text`.
pub(crate) fn slider(
    f: &mut Frame,
    id: &str,
    name: Name<'_>,
    value_text: &str,
    value: &mut f32,
    range: (f32, f32),
    disabled: bool,
) -> bool {
    let label = hidden_label(id);
    let before = *value;
    let opts = sys::optics_ui_slider_opts {
        box_: sys::optics_ui_box {
            disabled,
            ..Default::default()
        },
        label: label.as_ptr(),
        value: std::ptr::from_mut(value),
        min: range.0,
        max: range.1,
        step: 0.0,
        axis: sys::optics_ui_axis::OPTICS_UI_ROW,
        format: std::ptr::null(),
    };
    // SAFETY: as for `switch`.
    let changed = unsafe { sys::optics_ui_slider(f.as_raw(), &opts).changed };
    describe(f, name.title, name.description, Some(value_text));
    if disabled {
        *value = before;
        return false;
    }
    changed
}

/// A pop-up choice: optics-ui's combobox pattern, which owns the disclosure
/// semantics, the keyboard (arrows, Return/Space, Escape), click-outside
/// dismissal, and placement below the trigger. The kit only themes it.
///
/// The pattern names its disclosure after the current value and offers no
/// hook to name it after the setting; `optics_ui_a11y` cannot reach it
/// either, because the pattern's last node is internal (and while the menu is
/// open it is the last menu item, which an override would misname). Assistive
/// technology reads the row's title label immediately before the trigger.
pub(crate) fn choice(
    f: &mut Frame,
    kit: &Kit,
    id: &str,
    selected: &mut usize,
    items: &[&str],
    width: f32,
    disabled: bool,
) -> bool {
    if items.is_empty() {
        return false;
    }
    let p = kit.palette;
    let labels: Vec<CString> = items.iter().map(|item| c_string(item)).collect();
    let c_items: Vec<sys::optics_ui_combobox_item> = labels
        .iter()
        .map(|label| sys::optics_ui_combobox_item {
            label: label.as_ptr(),
            icon: sys::optics_ui_icon_id::OPTICS_UI_ICON_NONE,
            disabled: false,
        })
        .collect();
    let id_c = c_string(id);
    let mut index = i32::try_from((*selected).min(items.len() - 1)).unwrap_or(0);
    let opts = sys::optics_ui_combobox_opts {
        id: id_c.as_ptr(),
        items: c_items.as_ptr(),
        item_count: u32::try_from(c_items.len()).unwrap_or(u32::MAX),
        selected: &mut index,
        placeholder: std::ptr::null(),
        box_: sys::optics_ui_box {
            width,
            height: kit.control_height(),
            disabled,
            ..Default::default()
        },
        item_height: kit.scaled(28.0),
        popup_width: width,
    };
    let original = f.theme();
    f.set_theme(
        original
            .with_surface_sunken(p.control)
            .with_surface_elevated(p.elevated)
            .with_border(p.control_border)
            .with_hover(p.control_hover)
            .with_fg(if disabled { p.text_tertiary } else { p.text }),
    );
    // SAFETY: the frame's ui is live for the build; `id_c`, `labels`,
    // `c_items`, and `index` all outlive the call.
    let result = unsafe { sys::optics_ui_combobox(f.as_raw(), &opts) };
    f.set_theme(original);
    if disabled || !result.changed {
        return false;
    }
    match usize::try_from(index) {
        Ok(index) if index < items.len() && index != *selected => {
            *selected = index;
            true
        }
        _ => false,
    }
}

/// The width a segmented control needs to show every label whole: equal
/// segments as wide as the widest label, at the current text scale.
pub(crate) fn segmented_width(f: &Frame, kit: &Kit, items: &[&str]) -> f32 {
    let m = super::metrics();
    let track_pad = 2.0;
    let widest = items
        .iter()
        .map(|item| kit.measure(f, item, kit.design.typography.body))
        .fold(0.0_f32, f32::max);
    let segment = (widest + 2.0 * m.space_sm + m.space_md)
        .max(kit.scaled(64.0))
        .ceil();
    let count = items.len().max(1) as f32;
    segment * count + track_pad * (count - 1.0) + 2.0 * track_pad
}

/// A segmented control `width` px wide: a neutral raised thumb on a sunken
/// track, the quiet form a settings row wants (the stock skin fills the
/// chosen segment with the accent, which shouts in a form full of them).
/// Each segment is a button named by its own label.
pub(crate) fn segmented(
    f: &mut Frame,
    kit: &Kit,
    id: &str,
    selected: &mut usize,
    items: &[&str],
    width: f32,
) -> bool {
    let p = kit.palette;
    let before = *selected;
    let original = f.theme();
    f.set_theme(
        original
            .with_bg(p.sunken)
            .with_border(p.control_border)
            .with_accent(p.segment_thumb),
    );
    f.push_style(Style::new().with_bg_hover(p.control_hover));
    let height = kit.control_height();
    f.size_next(width, height);
    SegmentedControl::new(id)
        .height(height)
        .show_labels(f, items, selected);
    f.pop_style();
    f.set_theme(original);
    *selected != before
}

/// A single-line text field `width` px wide. Reports a change only when the
/// text changed: pressing Return in an untouched field is not an edit.
pub(crate) fn field(
    f: &mut Frame,
    kit: &Kit,
    id: &str,
    name: Name<'_>,
    buffer: &mut TextBuf,
    placeholder: Option<&str>,
    width: f32,
) -> bool {
    f.size_next(width, kit.control_height());
    let response = f.textedit(
        &format!("##{id}"),
        buffer,
        &TextEditOpts {
            placeholder,
            accept_tab: true,
            select_all_on_focus: true,
            ..Default::default()
        },
    );
    describe(f, name.title, name.description, None);
    response.changed
}

/// A labelled push button, `primary` for the one affirmative action on a
/// surface.
pub(crate) fn button(f: &mut Frame, kit: &Kit, label: &str, primary: bool, disabled: bool) -> bool {
    f.action(label)
        .variant(if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Default
        })
        .height(kit.control_height())
        .disabled(disabled)
        .show()
        .clicked
        && !disabled
}
