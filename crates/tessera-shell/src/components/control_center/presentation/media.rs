//! MPRIS now playing. Header and controls share the sheet's height budget.

use super::*;
use tessera_design::icons::Glyph;

fn player_icon(icons: &IconSet, player: &mpris::MediaSnapshot) -> Option<*mut c_void> {
    [&player.desktop_entry, &player.identity, &player.player]
        .into_iter()
        .filter(|key| !key.is_empty())
        .find_map(|key| icons.get(&key.trim_end_matches(".desktop").to_ascii_lowercase()))
        // Chrome can publish only "Chrome" and chrome.instanceNN, while
        // its XDG entry and StartupWMClass are both google-chrome.
        .or_else(|| {
            if player.identity.eq_ignore_ascii_case("chrome")
                || player.player.eq_ignore_ascii_case("chrome")
            {
                icons
                    .get("google-chrome")
                    .or_else(|| icons.get("com.google.chrome"))
            } else {
                None
            }
        })
        .or_else(|| icons.default_icon())
}

impl ControlCenter {
    pub(crate) fn render_bento_media_card(
        &mut self,
        f: &mut Frame,
        width: f32,
        hud: ControlCenterColors,
        type_scale: TypeScale,
        i18n: &Localizer,
    ) {
        let snapshot = &self.now_playing;
        let base = themes::hud(&hud);
        let muted = themes::hud_muted(base, &hud);
        let mut hovered = None;
        let text_w = (width - MEDIA_PAD * 2.0 - MEDIA_ART - 12.0).max(1.0);
        let title = if snapshot.title.is_empty() {
            i18n.text(Message::NotPlaying)
        } else {
            &snapshot.title
        };
        let source = if snapshot.artist.is_empty() {
            snapshot.identity.clone()
        } else {
            format!("{} · {}", snapshot.artist, snapshot.identity)
        };
        let title = ellipsize(f, title, type_scale.body, text_w);
        let source = ellipsize(f, &source, type_scale.footnote, text_w);
        let (border, border_width) = hud.tile_border(false);
        f.set_theme(base);
        f.column()
            .with_opts(&LayoutOpts {
                width,
                height: MEDIA_H,
                gap: MEDIA_GAP,
                padding: optics_ui::Insets::all(MEDIA_PAD),
                corner_radii: optics_ui::CornerRadii::uniform(20.0),
                bg: hud.surface_recessed,
                border,
                border_width,
                cross: Align::Stretch,
                ..Default::default()
            })
            .show(|f| {
                f.row()
                    .height(MEDIA_ART)
                    .gap(12.0)
                    .cross(Align::Center)
                    .show(|f| {
                        if let Some(cover) = &self.cover {
                            // SAFETY: the panel owns this upload through the frame.
                            unsafe {
                                f.image_rounded(cover.as_raw().cast(), MEDIA_ART, MEDIA_ART, 10.0)
                            };
                        } else if let Some(icon) = player_icon(&self.icons, snapshot) {
                            // SAFETY: the current app catalog owns this texture until
                            // a new catalog is delivered between frames.
                            unsafe { f.image(icon.cast(), MEDIA_ART, MEDIA_ART) };
                        } else {
                            f.centered(MEDIA_ART, MEDIA_ART, |f| {
                                f.icon(Glyph::Headphones.id(), 28.0)
                            });
                        }
                        f.column().width(text_w).gap(3.0).show(|f| {
                            display_label(f, &title, type_scale.body);
                            f.set_theme(muted);
                            secondary_label(f, &source, type_scale.footnote);
                            f.set_theme(base);
                        });
                    });

                let actions = [
                    (
                        "previous",
                        MediaCommand::Previous,
                        Message::MediaPrevious,
                        Glyph::SkipBack,
                        snapshot.can_previous,
                    ),
                    (
                        "play-pause",
                        MediaCommand::PlayPause,
                        if snapshot.playing {
                            Message::MediaPause
                        } else {
                            Message::MediaPlay
                        },
                        if snapshot.playing {
                            Glyph::Pause
                        } else {
                            Glyph::Play
                        },
                        snapshot.can_play_pause,
                    ),
                    (
                        "next",
                        MediaCommand::Next,
                        Message::MediaNext,
                        Glyph::SkipForward,
                        snapshot.can_next,
                    ),
                ];
                f.row()
                    .height(MEDIA_PLAY)
                    .gap(12.0)
                    .align(Align::Center)
                    .cross(Align::Center)
                    .show(|f| {
                        for (id, command, message, glyph, enabled) in actions {
                            let primary = command == MediaCommand::PlayPause;
                            let size = if primary { MEDIA_PLAY } else { 36.0 };
                            let (bg, fg, hover) = match (enabled, primary) {
                                (false, _) => (Color::TRANSPARENT, hud.text_muted, hud.text_muted),
                                (true, true) => (
                                    hud.accent,
                                    hud.accent_foreground,
                                    hud.accent_foreground.lerp(hud.accent, 0.16),
                                ),
                                (true, false) => (Color::TRANSPARENT, hud.text, hud.accent_text),
                            };
                            f.set_theme(base);
                            let response = inline_action(
                                f,
                                &format!("tessera-hud-media-{id}"),
                                i18n.text(message),
                                LayoutOpts {
                                    width: size,
                                    height: size,
                                    bg,
                                    disabled: !enabled,
                                    corner_radii: optics_ui::CornerRadii::uniform(size * 0.5),
                                    ..Default::default()
                                },
                                fg,
                                hover,
                                |f| {
                                    f.centered(size, size, |f| {
                                        f.icon(glyph.id(), if primary { 22.0 } else { 19.0 })
                                    })
                                },
                            );
                            if enabled && response.hovered {
                                hovered = Some((Tip::Media(message), response.rect));
                            }
                            if enabled
                                && response.clicked
                                && let Some(media) = &self.media
                            {
                                media.send(command);
                            }
                        }
                    });
            });
        f.set_theme(base);
        if let Some((tip, rect)) = hovered {
            self.hover_tip(tip, rect);
        }
    }
}

#[test]
fn desktop_entry_takes_priority_over_player_name_and_generic_icon() {
    let app = std::ptr::dangling_mut::<u8>().cast();
    let name = std::ptr::dangling_mut::<u16>().cast();
    let fallback = std::ptr::dangling_mut::<u32>().cast();
    let icons = IconSet::from_raw_with_default(
        [("google-chrome".into(), app), ("chrome".into(), name)].into(),
        Some(fallback),
    );
    let mut player = mpris::MediaSnapshot {
        desktop_entry: "Google-Chrome.desktop".into(),
        identity: "Chrome".into(),
        ..Default::default()
    };
    assert_eq!(player_icon(&icons, &player), Some(app));
    player.desktop_entry.clear();
    assert_eq!(player_icon(&icons, &player), Some(name));
    let chrome_only = IconSet::from_raw([("google-chrome".into(), app)].into());
    assert_eq!(player_icon(&chrome_only, &player), Some(app));
    player.identity.clear();
    assert_eq!(player_icon(&icons, &player), Some(fallback));
}
