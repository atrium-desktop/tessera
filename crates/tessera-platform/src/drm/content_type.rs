//! Connector `content type` (HDMI ITC/CN, DisplayPort content-type) driven
//! from the compositor's per-output content type (ADR-0271).
//!
//! Changing the property is a modeset-class change on some drivers (i915
//! marks the CRTC `mode_changed`), so the backend never forces a modeset for
//! it. A new value is applied only after a connector-only `TEST_ONLY`
//! without `ALLOW_MODESET` accepts it, or rides along with a modeset that
//! happens for another reason.

use std::collections::HashMap;

use drm::control::property;

/// The connector's `content type` enum handle and the values the driver
/// exposes for each kernel content type name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ConnectorContentTypeProperty {
    pub(super) handle: property::Handle,
    pub(super) no_data: u64,
    pub(super) photo: Option<u64>,
    pub(super) cinema: Option<u64>,
    pub(super) game: Option<u64>,
}

impl ConnectorContentTypeProperty {
    /// The value to program for `content_type`. A type the driver does not
    /// expose falls back to "No Data", never to a different type.
    pub(super) fn value_for(&self, content_type: tessera_primitives::ContentType) -> u64 {
        use tessera_primitives::ContentType;
        match content_type {
            ContentType::None => None,
            ContentType::Photo => self.photo,
            ContentType::Video => self.cinema,
            ContentType::Game => self.game,
        }
        .unwrap_or(self.no_data)
    }
}

/// Harvest the connector `content type` property. `None` when the connector
/// lacks it (it is typically HDMI-only) or lacks the "No Data" value.
pub(super) fn content_type_prop(
    props: &HashMap<String, property::Info>,
) -> Option<ConnectorContentTypeProperty> {
    let info = props.get("content type")?;
    let property::ValueType::Enum(values) = info.value_type() else {
        return None;
    };
    let (_, variants) = values.values();
    let find = |name: &std::ffi::CStr| {
        variants
            .iter()
            .find(|variant| variant.name() == name)
            .map(property::EnumValue::value)
    };
    Some(ConnectorContentTypeProperty {
        handle: info.handle(),
        no_data: find(c"No Data")?,
        photo: find(c"Photo"),
        cinema: find(c"Cinema"),
        game: find(c"Game"),
    })
}

/// What one output wants on its connector and what the kernel was last
/// given. Commits restate `written`; a modeset commit writes `wanted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ContentTypeState {
    pub(super) wanted: u64,
    pub(super) written: u64,
}

impl ContentTypeState {
    pub(super) fn new(property: Option<ConnectorContentTypeProperty>) -> Self {
        let no_data = property.map_or(0, |property| property.no_data);
        Self {
            wanted: no_data,
            written: no_data,
        }
    }

    /// The value a commit must carry: a modeset may change it, any other
    /// commit restates what the kernel already accepted.
    pub(super) fn commit_value(&self, modeset: bool) -> u64 {
        if modeset { self.wanted } else { self.written }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_primitives::ContentType;

    fn property(photo: bool, cinema: bool, game: bool) -> ConnectorContentTypeProperty {
        ConnectorContentTypeProperty {
            handle: property::Handle::from(std::num::NonZeroU32::new(9).unwrap()),
            no_data: 0,
            photo: photo.then_some(2),
            cinema: cinema.then_some(3),
            game: game.then_some(4),
        }
    }

    #[test]
    fn test_inv_arch_165_content_types_map_to_kernel_values() {
        let full = property(true, true, true);
        assert_eq!(full.value_for(ContentType::None), 0);
        assert_eq!(full.value_for(ContentType::Photo), 2);
        assert_eq!(full.value_for(ContentType::Video), 3);
        assert_eq!(full.value_for(ContentType::Game), 4);
        // A missing value degrades to "No Data", never to another type.
        let partial = property(false, true, false);
        assert_eq!(partial.value_for(ContentType::Game), 0);
        assert_eq!(partial.value_for(ContentType::Photo), 0);
        assert_eq!(partial.value_for(ContentType::Video), 3);
    }

    #[test]
    fn test_inv_arch_165_only_a_modeset_carries_an_unproven_value() {
        let mut state = ContentTypeState::new(Some(property(true, true, true)));
        assert_eq!(
            state,
            ContentTypeState {
                wanted: 0,
                written: 0
            }
        );
        state.wanted = 4;
        // An ordinary commit restates the accepted value.
        assert_eq!(state.commit_value(false), 0);
        // A modeset commit (already allowed to change the mode) applies it.
        assert_eq!(state.commit_value(true), 4);
    }
}
