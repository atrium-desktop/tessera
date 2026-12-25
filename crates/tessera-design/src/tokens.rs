//! Semantic visual tokens for the built-in dark and light appearances.

use crate::colors::{DialColors, DockColors, ProductColors, SceneColors};
use crate::colors::{mix_opaque, opaque};
use optics_ui::Color;
use tessera_desktop::settings::{ColorScheme, Contrast, DesktopPreferences, Material};
use tessera_theme::{ColorTheme, Semantic, ThemePalette, Variant};

/// The product design snapshot consumed by theme and material factories.
///
/// Components depend on semantic roles rather than literal color values. The
/// value is cheap to copy and leaves room for additional appearance variants
/// without changing component APIs.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Design {
    /// The resolved color scheme this snapshot implements. Always explicit —
    /// `System` never survives [`Design::for_scheme`].
    pub scheme: ColorScheme,
    /// The material every chrome body in this snapshot is drawn in. When it
    /// samples the backdrop, the bodies are the tint layer over the
    /// compositor's blurred capture: see [`Design::with_material`].
    pub material: Material,
    /// The contrast policy resolved into every surface edge and nested tile
    /// boundary: see [`Design::with_contrast`].
    pub contrast: Contrast,
    pub colors: ProductColors,
    palette: ThemePalette,
    pub(crate) semantic: Semantic,
    pub radii: Radii,
    pub strokes: Strokes,
    pub surfaces: SurfaceStyles,
    pub selection: SelectionStyles,
    pub preview: Preview,
    pub avatars: AvatarStyles,
    /// Contour policy for glyphs and labels drawn straight onto the desktop
    /// or onto chrome whose body cannot guarantee local contrast.
    pub floating_foreground: FloatingForeground,
    pub typography: TypeScale,
    pub scene: SceneColors,
    pub dock: DockColors,
}

impl Design {
    /// Cache the built-in snapshots used by scheme-only and render paths.
    pub fn dark() -> Self {
        static DARK: std::sync::LazyLock<Design> = std::sync::LazyLock::new(|| {
            Design::build(
                ColorTheme::default().dark,
                ColorScheme::Dark,
                Contrast::Normal,
            )
        });
        *DARK
    }

    pub fn light() -> Self {
        static LIGHT: std::sync::LazyLock<Design> = std::sync::LazyLock::new(|| {
            Design::build(
                ColorTheme::default().light,
                ColorScheme::Light,
                Contrast::Normal,
            )
        });
        *LIGHT
    }

    pub(crate) fn palette(&self) -> ThemePalette {
        self.palette
    }

    pub(crate) fn build(palette: ThemePalette, scheme: ColorScheme, contrast: Contrast) -> Self {
        let light = scheme == ColorScheme::Light;
        let semantic = palette.resolve(
            if light { Variant::Light } else { Variant::Dark },
            None,
            contrast == Contrast::High,
        );
        let colors = if light {
            crate::colors::light_appearance()
        } else {
            crate::colors::dark_appearance()
        };
        let product = ProductColors::new(semantic, light, contrast == Contrast::High);
        let dock = DockColors::new(semantic, light);
        let radii = Radii {
            menu_item: 7.0,
            popover: 12.0,
            panel_lg: 18.0,
            control: 12.0,
            card: 16.0,
            scrollbar: 2.5,
            chip: 16.0,
            cell: 22.0,
            application: 24.0,
        };
        Self {
            scheme,
            material: Material::Opaque,
            contrast,
            colors: product,
            palette,
            semantic,
            radii,
            strokes: Strokes {
                hairline: 1.0,
                scrollbar: 5.0,
            },
            surfaces: SurfaceStyles::new(
                scheme,
                Material::Opaque,
                contrast,
                &product,
                &dock,
                radii,
                1.0,
            ),
            selection: SelectionStyles {
                hover_tint: colors.selection_colors.surface_hover,
                selected_tint: colors.selection_colors.surface_selected,
            },
            preview: Preview {
                inactive_content_brightness: 0.74,
                focused: PreviewSelection {
                    scale: 1.0,
                    lift: 0.0,
                },
                staged: PreviewSelection {
                    scale: 1.06,
                    lift: 7.0,
                },
            },
            avatars: {
                let subtle = opaque(semantic.accent.subtle);
                let accent_fg = opaque(semantic.accent.foreground);
                let surface = opaque(semantic.surface);
                let recessed = opaque(semantic.recessed);
                let background = opaque(semantic.background);
                let high = contrast == Contrast::High;
                // Keep every gradient stop strictly within the contrast-bounded
                // plane between `accent.subtle` and darker (dark mode) / lighter
                // (light mode) neutral surfaces so `accent.foreground` preserves
                // WCAG AA (>= 4.5:1) across every built-in and custom theme.
                let persona_default = if high {
                    DefaultPortraitColors {
                        background_top: subtle,
                        background_bottom: subtle,
                        foreground: accent_fg,
                    }
                } else if light {
                    DefaultPortraitColors {
                        background_top: mix_opaque(subtle, surface, 0.45),
                        background_bottom: subtle,
                        foreground: accent_fg,
                    }
                } else {
                    DefaultPortraitColors {
                        background_top: subtle,
                        background_bottom: mix_opaque(subtle, recessed, 0.45),
                        foreground: accent_fg,
                    }
                };
                let lock_default = if high {
                    DefaultPortraitColors {
                        background_top: subtle,
                        background_bottom: subtle,
                        foreground: accent_fg,
                    }
                } else if light {
                    DefaultPortraitColors {
                        background_top: mix_opaque(subtle, background, 0.40),
                        background_bottom: subtle,
                        foreground: accent_fg,
                    }
                } else {
                    DefaultPortraitColors {
                        background_top: subtle,
                        background_bottom: mix_opaque(subtle, background, 0.45),
                        foreground: accent_fg,
                    }
                };
                AvatarStyles {
                    persona_header: AvatarStyle {
                        ring: product.panel_border,
                        ring_width: 1.0,
                        fallback_surface: subtle,
                        fallback_foreground: accent_fg,
                        default_portrait: persona_default,
                        initials_scale: 22.0 / 72.0,
                    },
                    lock_hero: AvatarStyle {
                        ring: colors.avatars.lock_ring,
                        ring_width: 1.0,
                        fallback_surface: product.application_accent,
                        fallback_foreground: product.on_accent,
                        default_portrait: lock_default,
                        initials_scale: 0.36,
                    },
                }
            },
            floating_foreground: FloatingForeground {
                primary: colors.floating_foreground.primary,
                contour: colors.floating_foreground.contour,
                text_contour_width: 0.75,
                glyph_contour_width: 1.0,
            },
            typography: TypeScale {
                caption: 10.0,
                footnote: 11.0,
                label: 12.0,
                body: 13.0,
                headline: 15.0,
                title: 20.0,
                hero: 24.0,
            },
            scene: colors.scene,
            dock,
        }
    }

    /// The design snapshot for one desktop color-scheme preference. `System`
    /// resolves through [`ColorScheme::or_dark`], so the returned snapshot's
    /// [`Design::scheme`] is always explicit.
    #[must_use]
    pub fn for_scheme(scheme: ColorScheme) -> Self {
        match scheme.or_dark() {
            ColorScheme::Dark | ColorScheme::System => Self::dark(),
            ColorScheme::Light => Self::light(),
        }
    }

    /// Resolve a complete preference snapshot. Material ceilings belong to
    /// the host, which may subsequently call `with_material`.
    #[must_use]
    pub fn for_preferences(preferences: &DesktopPreferences) -> Self {
        Self::from_theme(preferences, None)
    }

    /// A snapshot's external palette is read-only and never sent as an edit.
    pub fn from_theme(preferences: &DesktopPreferences, loaded: Option<ColorTheme>) -> Self {
        let scheme = preferences.color_scheme.or_dark();
        let contrast = preferences.effective_contrast();
        let theme = loaded
            .or_else(|| {
                preferences
                    .theme
                    .as_deref()
                    .and_then(tessera_theme::builtin)
            })
            .unwrap_or_default();
        let mut palette = if scheme == ColorScheme::Light {
            theme.light
        } else {
            theme.dark
        };
        if let Some(seed) = preferences.accent_color {
            palette.accent = seed;
        }
        Self::build(palette, scheme, contrast)
    }

    /// The appearance for `scheme` drawn in `material`.
    #[must_use]
    pub fn for_appearance(scheme: ColorScheme, material: Material) -> Self {
        Self::for_scheme(scheme).with_material(material)
    }

    /// The same appearance with every chrome body drawn in `material`.
    ///
    /// A material is one decision for the whole shell (ADR-0252): the panel,
    /// popover and both dock bodies change together, and every
    /// [`SurfaceRole`] is re-derived from them, so no component can end up
    /// on a different material from its neighbours by reading a palette
    /// color instead of a role.
    ///
    /// The palette declares every body fully opaque; a material only sets
    /// their alpha. Translucency is pure alpha over unblurred content, so it
    /// is tuned per body: text-bearing popovers stay the most solid, and the
    /// dock — which carries glyphs, not prose — is the most open.
    ///
    /// A material that samples the backdrop keeps the same bodies as its
    /// *tint*: the compositor draws the blurred (or refracted) capture
    /// beneath each body, and the body's fill sits over it (ADR-0253). A
    /// blurred backdrop carries no detail that competes with text, so these
    /// bodies are more open than the translucent ones.
    #[must_use]
    pub fn with_material(mut self, material: Material) -> Self {
        let alpha = BodyAlpha::for_material(self.scheme, material);
        // Derive every material body from the palette's canonical opaque
        // semantic surface roles so repeated material switches stay pure.
        let surface = opaque(self.semantic.surface);
        self.colors.popover_surface = surface.with_alpha(alpha.popover);
        self.colors.panel_surface = surface.with_alpha(alpha.panel);
        self.dock.bar_surface_expanded = surface.with_alpha(alpha.dock_expanded);
        self.dock.bar_surface_collapsed =
            opaque(self.semantic.hover).with_alpha(alpha.dock_collapsed);
        self.surfaces = SurfaceStyles::new(
            self.scheme,
            material,
            self.contrast,
            &self.colors,
            &self.dock,
            self.radii,
            self.strokes.hairline,
        );
        self.material = material;
        self
    }

    /// The same appearance with `contrast` applied to surface boundaries.
    ///
    /// Normal contrast keeps solid (`Opaque`) and `LiquidGlass` chrome
    /// borderless — solid surfaces separate through analytic shadow and tonal
    /// lift, and `LiquidGlass` draws its own optical rim in shader. High
    /// contrast restores explicit, strong hairlines across every chrome edge
    /// and Dial tile.
    #[must_use]
    pub fn with_contrast(self, contrast: Contrast) -> Self {
        if self.contrast == contrast {
            return self;
        }
        Self::build(self.palette, self.scheme, contrast).with_material(self.material)
    }

    /// Dial's colors in this snapshot's material and contrast.
    ///
    /// Dial keeps its own solid-surface hierarchy (ADR-0176),
    /// but its card bodies are chrome bodies like any other (ADR-0252): they
    /// take the floating panel's alpha, so the sheet is translucent or glass
    /// exactly when the Dock is. Nested tiles inside a card take the same
    /// alpha, so they keep a tonal step from the card instead of punching an
    /// opaque hole in it. Ink, accents and controls are untouched.
    #[must_use]
    pub fn dial_colors(&self) -> DialColors {
        let mut colors = DialColors::for_design(self);
        let alpha = self.colors.panel_surface.components().3;
        colors.surface = colors.surface.with_alpha(alpha);
        colors.surface_recessed = colors.surface_recessed.with_alpha(alpha);
        colors
    }

    /// Whether this snapshot implements the light appearance.
    #[must_use]
    pub fn is_light(&self) -> bool {
        self.scheme == ColorScheme::Light
    }
}

impl Default for Design {
    fn default() -> Self {
        Self::dark()
    }
}

/// Body alpha per material.
///
/// Translucent values are chosen so that the worst case — a dark body over a
/// white page, or a light body over a black one — still leaves the body's
/// own text at well over 4.5:1: at 0.82 a dark panel over white composites
/// to roughly (69, 69, 70), against near-white label text.
#[derive(Debug, Clone, Copy)]
struct BodyAlpha {
    popover: u8,
    panel: u8,
    dock_expanded: u8,
    dock_collapsed: u8,
}

impl BodyAlpha {
    fn for_material(scheme: ColorScheme, material: Material) -> Self {
        match (material, scheme.or_dark()) {
            (Material::Translucent, ColorScheme::Light) => Self {
                popover: 236,
                panel: 214,
                dock_expanded: 196,
                dock_collapsed: 212,
            },
            (Material::Translucent, _) => Self {
                popover: 230,
                panel: 209,
                dock_expanded: 189,
                dock_collapsed: 204,
            },
            // Tint over a blurred capture: the frost already removes the
            // detail that makes unblurred content compete with text.
            (Material::Frosted, ColorScheme::Light) => Self {
                popover: 222,
                panel: 204,
                dock_expanded: 188,
                dock_collapsed: 204,
            },
            (Material::Frosted, _) => Self {
                popover: 214,
                panel: 194,
                dock_expanded: 176,
                dock_collapsed: 194,
            },
            // Tint over a refracting lens: the glass carries its own rim and
            // frost, so the body is the most open of all.
            (Material::LiquidGlass, ColorScheme::Light) => Self {
                popover: 208,
                panel: 184,
                dock_expanded: 160,
                dock_collapsed: 184,
            },
            (Material::LiquidGlass, _) => Self {
                popover: 196,
                panel: 168,
                dock_expanded: 140,
                dock_collapsed: 168,
            },
            _ => Self {
                popover: 255,
                panel: 255,
                dock_expanded: 255,
                dock_collapsed: 255,
            },
        }
    }
}

/// Shared radii in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Radii {
    pub menu_item: f32,
    pub popover: f32,
    /// The corner radius of a large content panel: the dock bar, Reel
    /// strip, a live-preview popover, a modal body, the pixel loupe.
    ///
    /// Named for what it is. It carried the name `glass_panel` while chrome was
    /// an analytic glass body; the radius is the same number, and the name now
    /// describes the shape rather than a material that no longer exists.
    pub panel_lg: f32,
    pub control: f32,
    pub card: f32,
    pub scrollbar: f32,
    /// Compact status pills.
    pub chip: f32,
    /// Launcher grid cells.
    pub cell: f32,
    /// Application-level modal panels.
    pub application: f32,
}

/// Shared stroke widths in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Strokes {
    pub hairline: f32,
    pub scrollbar: f32,
}

/// The only permitted label sizes in chrome, in logical pixels. Components
/// snap their text to the nearest step instead of choosing arbitrary sizes,
/// keeping every surface on one readable hierarchy. Scheme-invariant.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct TypeScale {
    /// Smallest auxiliary text (badges, timestamps, fine print).
    pub caption: f32,
    /// Secondary annotations below body text.
    pub footnote: f32,
    /// Control and row labels.
    pub label: f32,
    /// Default reading size.
    pub body: f32,
    /// Section headers and emphasized rows.
    pub headline: f32,
    /// Panel and dialog titles.
    pub title: f32,
    /// The single largest display step, reserved for hero text.
    pub hero: f32,
}

/// Semantic role of one chrome surface.
///
/// Roles name a chrome surface's elevation and use, never a material
/// intensity. Every role resolves to a fill, an edge policy driven by
/// `(Material, Contrast)`, a corner radius, and an analytic elevation shadow
/// tuned for the active color scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceRole {
    /// Compact floating status pills (the desktop widget shelf).
    Chip,
    /// A one-line name bubble anchored to an owner.
    Tooltip,
    /// Text-bearing transient surfaces (context menus).
    Menu,
    /// Edge-anchored sheets and notification cards, including stacked banners.
    Sheet,
    /// Floating panels that carry content: Reel, live previews.
    FloatingPanel,
    /// The panel that owns attention: prompts, pickers, the pivot.
    ProminentPanel,
    /// The dock bar.
    Dock,
    /// A square chrome cell that holds an icon or a reading, such as a Control
    /// Center tile.
    Tile,
}

impl SurfaceRole {
    /// Whether this role floats above arbitrary desktop content rather than
    /// sitting on the panel canvas, and therefore needs a separating shadow.
    #[must_use]
    pub fn floats(self) -> bool {
        !matches!(self, SurfaceRole::Tile)
    }
}

/// Per-role flat surface policy.
///
/// `body` is the opaque fill, `border` the hairline stroke, and the shadow is
/// configured in logical pixels (`shadow_alpha` 0 disables it). Everything
/// here is a painted value: a role's cost is one rounded-rect fill, which is
/// the reason the product can hold a steady frame time with chrome on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SurfaceStyle {
    pub body: Color,
    pub border: Color,
    pub border_width: f32,
    pub radius: f32,
    pub shadow_alpha: f32,
    pub shadow_blur: f32,
    pub shadow_offset_y: f32,
}

impl SurfaceStyle {
    const fn new(
        body: Color,
        border: Color,
        border_width: f32,
        radius: f32,
        shadow_alpha: f32,
        shadow_blur: f32,
        shadow_offset_y: f32,
    ) -> Self {
        Self {
            body,
            border,
            border_width,
            radius,
            shadow_alpha,
            shadow_blur,
            shadow_offset_y,
        }
    }

    /// The same surface with a different corner radius — a role that morphs
    /// (the dock capsule) keeps one fill and changes only its corners.
    #[must_use]
    pub const fn with_radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// The same surface with a different body, for a role that swaps its tone
    /// between rest and activity without changing its geometry.
    #[must_use]
    pub const fn with_body(mut self, body: Color) -> Self {
        self.body = body;
        self
    }
}

/// Role-indexed flat surface policies for one appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SurfaceStyles {
    pub chip: SurfaceStyle,
    pub tooltip: SurfaceStyle,
    pub menu: SurfaceStyle,
    pub floating_panel: SurfaceStyle,
    pub prominent_panel: SurfaceStyle,
    pub dock: SurfaceStyle,
    pub tile: SurfaceStyle,
}

impl SurfaceStyles {
    /// Resolve the surface style for every role from one appearance triad.
    ///
    /// Edge policy is a single pure rule on `(Material, Contrast)`:
    /// - `Contrast::High`: explicit high-contrast hairline on every floating body.
    /// - `Material::Opaque`: borderless — solid chrome separates via analytic
    ///   elevation shadow and surface tone rather than a wireframe outline.
    /// - `Material::LiquidGlass`: borderless in UI — the compute shader renders
    ///   its own directional `rim_light` and `ambient_fresnel`, which a flat
    ///   UI stroke would clash with.
    /// - `Material::Translucent | Material::Frosted`: subtle hairline rim,
    ///   since neither draws an optical shader edge.
    ///
    /// Shadows are tuned per color scheme: dark chrome floats over dark
    /// windows and needs a deeper shadow alpha than light chrome over bright
    /// surfaces.
    fn new(
        scheme: ColorScheme,
        material: Material,
        contrast: Contrast,
        colors: &ProductColors,
        dock: &DockColors,
        radii: Radii,
        hairline: f32,
    ) -> Self {
        let edge = |rim: Color| match (contrast, material) {
            (Contrast::High, _) => (colors.high_contrast_border, hairline),
            (Contrast::Normal, Material::Opaque | Material::LiquidGlass) => {
                (Color::TRANSPARENT, 0.0)
            }
            (Contrast::Normal, Material::Translucent | Material::Frosted) => (rim, hairline),
        };
        let (panel_border, panel_border_w) = edge(colors.panel_border);
        let (popover_border, popover_border_w) = edge(colors.popover_border);

        let is_light = scheme == ColorScheme::Light;
        let (chip_a, tooltip_a, menu_a, panel_a, prominent_a, dock_a) = if is_light {
            (0.16, 0.16, 0.20, 0.20, 0.24, 0.22)
        } else {
            (0.28, 0.26, 0.36, 0.36, 0.42, 0.38)
        };

        Self {
            chip: SurfaceStyle::new(
                colors.panel_surface,
                panel_border,
                panel_border_w,
                radii.chip,
                chip_a,
                6.0,
                3.0,
            ),
            tooltip: SurfaceStyle::new(
                colors.panel_surface,
                panel_border,
                panel_border_w,
                radii.chip,
                tooltip_a,
                10.0,
                5.0,
            ),
            menu: SurfaceStyle::new(
                colors.popover_surface,
                popover_border,
                popover_border_w,
                radii.popover,
                menu_a,
                18.0,
                8.0,
            ),
            floating_panel: SurfaceStyle::new(
                colors.panel_surface,
                panel_border,
                panel_border_w,
                radii.panel_lg,
                panel_a,
                18.0,
                8.0,
            ),
            prominent_panel: SurfaceStyle::new(
                colors.panel_surface,
                panel_border,
                panel_border_w,
                radii.panel_lg,
                prominent_a,
                22.0,
                10.0,
            ),
            dock: SurfaceStyle::new(
                dock.bar_surface_expanded,
                panel_border,
                panel_border_w,
                radii.panel_lg,
                dock_a,
                18.0,
                3.0,
            ),
            tile: SurfaceStyle::new(
                colors.card_surface,
                Color::TRANSPARENT,
                0.0,
                radii.control,
                0.0,
                0.0,
                0.0,
            ),
        }
    }

    #[must_use]
    pub fn for_role(self, role: SurfaceRole) -> SurfaceStyle {
        match role {
            SurfaceRole::Chip => self.chip,
            SurfaceRole::Tooltip => self.tooltip,
            SurfaceRole::Menu => self.menu,
            // Nearby cards can cast overlapping shadows. Keep the same body
            // as floating panels with a shorter, lighter shadow at the edge.
            SurfaceRole::Sheet => SurfaceStyle {
                shadow_alpha: self.floating_panel.shadow_alpha * 0.5,
                shadow_blur: 12.0,
                shadow_offset_y: 3.0,
                ..self.floating_panel
            },
            SurfaceRole::FloatingPanel => self.floating_panel,
            SurfaceRole::ProminentPanel => self.prominent_panel,
            SurfaceRole::Dock => self.dock,
            SurfaceRole::Tile => self.tile,
        }
    }
}

/// Paint hierarchy for interactive content hosted inside one surface.
///
/// Hover and selection are quiet painted washes on top of the parent body.
/// Neither creates a second surface, an outline, or an accent tint: the
/// selection reads through luminance against the role's own fill.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SelectionStyles {
    pub hover_tint: Color,
    pub selected_tint: Color,
}

/// Shared presentation policy for live window previews.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Preview {
    /// Opaque brightness of siblings while one preview is focused.
    pub inactive_content_brightness: f32,
    /// Quiet selection used inside an anchored preview panel.
    pub focused: PreviewSelection,
    /// Foreground staging used by Reel.
    pub staged: PreviewSelection,
}

impl Preview {
    #[must_use]
    pub fn selection(self, style: PreviewSelectionStyle) -> PreviewSelection {
        match style {
            PreviewSelectionStyle::Focused => self.focused,
            PreviewSelectionStyle::Staged => self.staged,
        }
    }
}

/// Named selection treatments for preview cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSelectionStyle {
    /// Optical focus only; card geometry remains stationary.
    Focused,
    /// Optical focus plus a restrained scale and upward lift.
    Staged,
}

/// Geometry adjustment associated with a preview selection treatment.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PreviewSelection {
    pub scale: f32,
    pub lift: f32,
}

/// Semantic role of a persona portrait within product chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarRole {
    PersonaHeader,
    LockHero,
}

/// Semantic sRGB color stops for the built-in default portrait silhouette.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DefaultPortraitColors {
    pub background_top: Color,
    pub background_bottom: Color,
    pub foreground: Color,
}

impl DefaultPortraitColors {
    /// Extract raw `[r, g, b]` triples for theme-agnostic portrait rasterizers.
    #[must_use]
    pub fn to_rgb_triples(self) -> ([u8; 3], [u8; 3], [u8; 3]) {
        let rgb = |c: Color| {
            let (r, g, b, _) = c.components();
            [r, g, b]
        };
        (
            rgb(self.background_top),
            rgb(self.background_bottom),
            rgb(self.foreground),
        )
    }
}

/// Host-rendered frame and fallback policy for a persona portrait.
///
/// Portrait content, source precedence, and animation do not belong here;
/// they remain owned by `tessera-avatar::persona`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct AvatarStyle {
    pub ring: Color,
    pub ring_width: f32,
    pub fallback_surface: Color,
    pub fallback_foreground: Color,
    pub default_portrait: DefaultPortraitColors,
    /// Initials font size as a fraction of the host-provided portrait size.
    pub initials_scale: f32,
}

/// Role-indexed persona portrait styles for one appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct AvatarStyles {
    pub persona_header: AvatarStyle,
    pub lock_hero: AvatarStyle,
}

impl AvatarStyles {
    #[must_use]
    pub fn for_role(self, role: AvatarRole) -> AvatarStyle {
        match role {
            AvatarRole::PersonaHeader => self.persona_header,
            AvatarRole::LockHero => self.lock_hero,
        }
    }
}

/// Foreground-separation policy for text and glyphs that float on arbitrary
/// desktop content.
///
/// A single foreground color cannot guarantee local contrast over an
/// arbitrary wallpaper or application surface. A restrained contour keeps the
/// core legible on bright or visually busy regions while disappearing
/// naturally over dark regions. Text and glyphs share one contour color; only
/// their geometry-specific widths differ. The dock's collapsed capsule and
/// its workspace ticks are the surfaces that still need this.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FloatingForeground {
    /// Core tone shared by floating labels, symbols, and active indicators.
    pub primary: Color,
    /// Contour/underlay shared by every floating foreground form.
    pub contour: Color,
    /// Fine contour for compact text, in logical pixels.
    pub text_contour_width: f32,
    /// Contour for vector, raster, and geometric glyphs, in logical pixels.
    pub glyph_contour_width: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_design_uses_the_dark_color_appearance() {
        let design = Design::dark();
        assert_eq!(design.scheme, ColorScheme::Dark);
        assert!(!design.is_light());
        assert_eq!(
            design,
            Design::for_preferences(&DesktopPreferences::default())
        );
        assert_eq!(design.radii.menu_item, 7.0);
    }

    #[test]
    fn for_scheme_resolves_system_to_the_dark_fallback() {
        assert_eq!(Design::for_scheme(ColorScheme::System), Design::dark());
        assert_eq!(Design::for_scheme(ColorScheme::Dark), Design::dark());
        assert_eq!(Design::for_scheme(ColorScheme::Light), Design::light());
        assert_eq!(Design::light().scheme, ColorScheme::Light);
        assert!(Design::light().is_light());
    }

    #[test]
    fn light_palette_inverts_ink_and_surface_while_sharing_geometry() {
        let light = Design::light();
        let dark = Design::dark();
        // Dark ink on white-ish surfaces.
        let (r, g, b, a) = light.colors.application_text.components();
        assert!(r < 80 && g < 80 && b < 90 && a == 255);
        let (r, g, b, a) = light.colors.application_surface.components();
        assert!(r > 220 && g > 220 && b > 220 && a == 255);
        // Tints and tracks become dark washes instead of white ones.
        let (r, g, b, _) = light.colors.menu_surface_hover.components();
        assert!(r < 64 && g < 64 && b < 64);
        // Radii, strokes, and preview policy are scheme-invariant.
        assert_eq!(light.radii, dark.radii);
        assert_eq!(light.strokes, dark.strokes);
        assert_eq!(light.preview, dark.preview);
        // Every semantic role stays populated.
        assert_eq!(light.colors.slider_fill, light.colors.application_accent);
        let (_, _, _, popover_alpha) = light.colors.popover_surface.components();
        assert!(popover_alpha > 200);
    }

    #[test]
    fn modal_scrim_text_stays_light_in_both_appearances() {
        // The scrim veil stays a dark wash in both appearances, so content
        // drawn directly on it keeps a light tone in both too — the light
        // scheme's page-appropriate ink would be illegible over the wash.
        for design in [Design::dark(), Design::light()] {
            let (r, g, b, a) = design.colors.modal_scrim_text.components();
            assert!(r > 220 && g > 220 && b > 220 && a == 255);
        }
    }

    #[test]
    fn parent_modal_scrim_and_attention_pulse_tokens_are_valid() {
        for design in [Design::dark(), Design::light()] {
            let (_, _, _, scrim_alpha) = design.colors.parent_modal_scrim.components();
            assert!((100..=160).contains(&scrim_alpha));
            let (_, _, _, pulse_alpha) = design.colors.attention_pulse_border.components();
            assert!(pulse_alpha >= 200);
        }
    }

    #[test]
    fn launcher_field_body_follows_the_scheme() {
        // Dark appearance: a dark body following the scheme.
        let dark = Design::dark().colors;
        let (r, g, b, a) = dark.launcher_field_surface.components();
        assert!(
            r < 60 && g < 60 && b < 80,
            "dark field is a dark body: ({r}, {g}, {b})"
        );
        // The search field sits over the full-screen launcher sheet, which is
        // itself a flat painted cover, so the field must be opaque enough to
        // separate from it without a backdrop effect.
        assert!(a >= 230, "and opaque enough to stand alone: {a}");

        // Light appearance: a light body, matching its page tone.
        let light = Design::light().colors;
        let (r, g, b, _) = light.launcher_field_surface.components();
        assert!(
            r > 240 && g > 240 && b > 240,
            "light field is a light body: ({r}, {g}, {b})"
        );

        // The grid selection wash follows the scheme the same way: dark ink
        // in the dark appearance, white in the light one.
        let (dr, dg, db, _) = dark.launcher_selection_surface.components();
        assert!(
            dr < 40 && dg < 40 && db < 50,
            "dark selection is a dark wash: ({dr}, {dg}, {db})"
        );
        let (lr, lg, lb, _) = light.launcher_selection_surface.components();
        assert!(
            lr > 240 && lg > 240 && lb > 240,
            "light selection is a light wash: ({lr}, {lg}, {lb})"
        );
    }

    #[test]
    fn popover_surface_and_menu_contrast_follow_scheme() {
        // Dark appearance: a near-opaque dark body with bright, high-contrast text.
        let dark = Design::dark();
        let (dr, dg, db, da) = dark.colors.popover_surface.components();
        assert!(
            dr < 50 && dg < 50 && db < 60,
            "dark popover is a dark body: ({dr}, {dg}, {db})"
        );
        assert!(
            da > 200,
            "popover surface has solid legibility opacity: {da}"
        );
        let (mr, mg, mb, ma) = dark.colors.menu_text.components();
        assert!(mr > 220 && mg > 220 && mb > 220 && ma == 255);
        let (hr, hg, hb, ha) = dark.colors.menu_text_heading.components();
        assert!(hr > 150 && hg > 150 && hb > 180 && ha == 255);

        // Light appearance: a near-opaque light body with dark, high-contrast ink.
        let light = Design::light();
        let (lr, lg, lb, la) = light.colors.popover_surface.components();
        assert!(
            lr > 240 && lg > 240 && lb > 240,
            "light popover is a light body: ({lr}, {lg}, {lb})"
        );
        assert!(
            la > 200,
            "light popover surface has solid legibility opacity: {la}"
        );
        let (mr, mg, mb, ma) = light.colors.menu_text.components();
        assert!(mr < 50 && mg < 50 && mb < 60 && ma == 255);
        let (hr, hg, hb, ha) = light.colors.menu_text_heading.components();
        assert!(hr < 120 && hg < 120 && hb < 140 && ha == 255);
    }

    #[test]
    fn floating_foreground_uses_one_restrained_contour_family() {
        let floating = Design::dark().floating_foreground;
        let colors = crate::colors::dark_appearance().floating_foreground;
        assert_eq!(floating.primary, colors.primary);
        assert_eq!(floating.contour, colors.contour);
        assert!(floating.text_contour_width > 0.0);
        assert!(floating.text_contour_width < floating.glyph_contour_width);
        assert!(floating.glyph_contour_width <= 1.0);
    }

    #[test]
    fn selection_is_neutral_borderless_policy() {
        let design = Design::dark();
        let selection = design.selection;
        let colors = crate::colors::dark_appearance().selection_colors;
        assert_eq!(selection.hover_tint, colors.surface_hover);
        assert_eq!(selection.selected_tint, colors.surface_selected);
        assert_eq!(design.preview.inactive_content_brightness, 0.74);
    }

    #[test]
    fn surface_roles_name_elevation_through_shadow_and_fill_only() {
        let surfaces = Design::dark().surfaces;
        assert!(surfaces.chip.shadow_blur < surfaces.floating_panel.shadow_blur);
        assert!(surfaces.floating_panel.shadow_blur < surfaces.prominent_panel.shadow_blur);
        // Every floating role has a separating shadow; the tile role sits on
        // a panel canvas and must not cast one.
        for role in FLOATING_ROLES {
            assert!(role.floats(), "{role:?} floats above arbitrary content");
            assert!(surfaces.for_role(role).shadow_alpha > 0.0);
            assert!(surfaces.for_role(role).shadow_blur > 0.0);
        }
        assert!(!SurfaceRole::Tile.floats());
        assert_eq!(surfaces.for_role(SurfaceRole::Tile).shadow_alpha, 0.0);
    }

    const FLOATING_ROLES: [SurfaceRole; 7] = [
        SurfaceRole::Sheet,
        SurfaceRole::Chip,
        SurfaceRole::Tooltip,
        SurfaceRole::Menu,
        SurfaceRole::FloatingPanel,
        SurfaceRole::ProminentPanel,
        SurfaceRole::Dock,
    ];

    fn every_appearance(material: Material) -> [Design; 2] {
        [
            Design::for_appearance(ColorScheme::Dark, material),
            Design::for_appearance(ColorScheme::Light, material),
        ]
    }

    #[test]
    fn surface_edge_policy_follows_material_and_contrast() {
        for material in Material::ALL {
            for design in every_appearance(material) {
                for role in FLOATING_ROLES {
                    let style = design.surfaces.for_role(role);
                    assert!(style.radius > 0.0, "{role:?} has a rounded body");
                    match material {
                        Material::Opaque | Material::LiquidGlass => {
                            assert_eq!(
                                style.border_width, 0.0,
                                "{role:?} in {material:?} is borderless in normal contrast"
                            );
                            assert_eq!(style.border, Color::TRANSPARENT);
                        }
                        Material::Translucent | Material::Frosted => {
                            assert_eq!(
                                style.border_width, design.strokes.hairline,
                                "{role:?} in {material:?} carries a subtle hairline rim"
                            );
                            assert_ne!(style.border, Color::TRANSPARENT);
                        }
                    }

                    // High contrast always restores explicit strong borders.
                    let hc = design.with_contrast(Contrast::High);
                    let hc_style = hc.surfaces.for_role(role);
                    assert_eq!(hc_style.border_width, design.strokes.hairline);
                    assert_eq!(hc_style.border, hc.colors.high_contrast_border);
                    // Switching back to normal contrast is lossless.
                    assert_eq!(hc.with_contrast(Contrast::Normal), design);
                }
            }
        }
    }

    #[test]
    fn sheets_retain_the_panel_body_with_a_lighter_shadow() {
        for design in [Design::dark(), Design::light()] {
            let panel = design.surfaces.floating_panel;
            let sheet = design.surfaces.for_role(SurfaceRole::Sheet);
            assert_eq!(sheet.body, panel.body);
            assert_eq!(sheet.border, panel.border);
            assert!(sheet.shadow_alpha < panel.shadow_alpha);
            assert!(sheet.shadow_blur < panel.shadow_blur);
            assert!(sheet.shadow_offset_y < panel.shadow_offset_y);
        }
    }

    #[test]
    fn dark_elevation_shadows_are_deeper_than_light_shadows() {
        let dark = Design::dark();
        let light = Design::light();
        for role in FLOATING_ROLES {
            assert!(
                dark.surfaces.for_role(role).shadow_alpha
                    > light.surfaces.for_role(role).shadow_alpha,
                "{role:?} dark shadow should be deeper than light shadow"
            );
        }
    }

    #[test]
    fn dial_tiles_are_borderless_in_normal_contrast_and_bordered_in_high_contrast() {
        for scheme in [ColorScheme::Dark, ColorScheme::Light] {
            let normal = Design::for_scheme(scheme).dial_colors();
            assert_eq!(normal.tile_border_width, 0.0);
            assert_eq!(normal.tile_border(false), (Color::TRANSPARENT, 0.0));
            assert_eq!(normal.tile_border(true), (Color::TRANSPARENT, 0.0));

            let hc = Design::for_scheme(scheme)
                .with_contrast(Contrast::High)
                .dial_colors();
            assert_eq!(hc.tile_border_width, 1.0);
            assert_eq!(hc.border.components().3, 255);
            assert_eq!(hc.tile_border(false), (hc.border, 1.0));
            assert_eq!(hc.tile_border(true), (hc.accent, 1.0));
            assert_ne!(hc.text_muted, normal.text_muted);
            assert_ne!(hc.control_track, normal.control_track);
        }
    }

    #[test]
    fn the_opaque_material_lets_nothing_through() {
        for design in every_appearance(Material::Opaque) {
            assert_eq!(design.material, Material::Opaque);
            for role in FLOATING_ROLES {
                let alpha = design.surfaces.for_role(role).body.components().3;
                assert_eq!(alpha, 255, "{role:?} in {:?}", design.scheme);
            }
            assert_eq!(design.dock.bar_surface_collapsed.components().3, 255);
        }
        assert_eq!(
            Design::dark(),
            Design::for_appearance(ColorScheme::Dark, Material::Opaque)
        );
        assert_eq!(
            Design::light(),
            Design::for_appearance(ColorScheme::Light, Material::Opaque)
        );
    }

    #[test]
    fn the_translucent_material_is_see_through_but_stays_legible() {
        // Pure alpha over unblurred content: open enough to read as a
        // material, solid enough that a body's own text survives any page
        // beneath it. Text-bearing popovers are the most solid body.
        for design in every_appearance(Material::Translucent) {
            assert_eq!(design.material, Material::Translucent);
            for role in FLOATING_ROLES {
                let alpha = design.surfaces.for_role(role).body.components().3;
                assert!(
                    (180..255).contains(&alpha),
                    "{role:?} in {:?} is translucent but legible: {alpha}",
                    design.scheme
                );
            }
            let menu = design.surfaces.menu.body.components().3;
            let panel = design.surfaces.floating_panel.body.components().3;
            let dock = design.surfaces.dock.body.components().3;
            assert!(menu > panel && panel > dock, "{menu} > {panel} > {dock}");
        }
    }

    #[test]
    fn a_material_changes_every_body_together_and_nothing_else() {
        let opaque = Design::dark();
        let translucent = opaque.with_material(Material::Translucent);
        assert_ne!(opaque.surfaces, translucent.surfaces);
        assert_ne!(
            opaque.dock.bar_surface_expanded,
            translucent.dock.bar_surface_expanded
        );
        // Hue is the palette's; the material only owns alpha. Straight sRGB
        // colors preserve RGB channels verbatim across alpha changes.
        let (r0, g0, b0, _) = opaque.colors.panel_surface.components();
        let (r1, g1, b1, a1) = translucent.colors.panel_surface.components();
        assert_eq!((r0, g0, b0), (r1, g1, b1));
        assert!(a1 < 255);
        assert_eq!(
            translucent.colors.panel_surface.with_alpha(255),
            opaque.colors.panel_surface
        );
        // Ink, geometry and every non-body token are untouched.
        assert_eq!(opaque.colors.menu_text, translucent.colors.menu_text);
        assert_eq!(opaque.colors.card_surface, translucent.colors.card_surface);
        assert_eq!(opaque.radii, translucent.radii);
        assert_eq!(opaque.typography, translucent.typography);
        // Switching back is lossless.
        assert_eq!(translucent.with_material(Material::Opaque), opaque);
    }

    #[test]
    fn the_dial_body_follows_the_material() {
        for material in Material::ALL {
            for design in every_appearance(material) {
                let cc = design.dial_colors();
                let panel = design.colors.panel_surface.components().3;
                assert_eq!(cc.surface.components().3, panel, "{material:?}");
                assert_eq!(cc.surface_recessed.components().3, panel, "{material:?}");
                let palette = DialColors::for_scheme(design.scheme);
                assert_eq!(cc.text, palette.text, "ink is not a material");
                assert_eq!(cc.accent, palette.accent);
                if material == Material::Opaque {
                    assert_eq!(cc, palette, "opaque is the palette itself");
                }
            }
        }
    }

    #[test]
    fn a_sampled_material_tints_its_backdrop_more_openly_than_bare_alpha() {
        // Over a blurred capture the body is a tint, not the whole surface:
        // it is more open than translucent, glass more open than frost, and
        // the legibility order (menu > panel > dock) holds in every one.
        for scheme in [ColorScheme::Dark, ColorScheme::Light] {
            let alpha = |material| {
                let design = Design::for_appearance(scheme, material);
                assert_eq!(design.material, material);
                (
                    design.surfaces.menu.body.components().3,
                    design.surfaces.floating_panel.body.components().3,
                    design.surfaces.dock.body.components().3,
                )
            };
            let translucent = alpha(Material::Translucent);
            let frosted = alpha(Material::Frosted);
            let glass = alpha(Material::LiquidGlass);
            for (cheaper, dearer) in [(translucent, frosted), (frosted, glass)] {
                assert!(cheaper.0 > dearer.0 && cheaper.1 > dearer.1 && cheaper.2 > dearer.2);
            }
            for (menu, panel, dock) in [frosted, glass] {
                assert!(menu > panel && panel > dock, "{menu} > {panel} > {dock}");
                assert!(dock >= 128, "a glass body still carries a visible tint");
            }
        }
    }

    #[test]
    fn text_bearing_surfaces_resolve_to_the_legible_popover_body() {
        // Menus and tooltips float over arbitrary content and carry text, so
        // they take the palettes' highest-contrast body rather than the shared
        // neutral panel tone.
        let dark = Design::dark();
        assert_eq!(dark.surfaces.menu.body, dark.colors.popover_surface);
        assert_eq!(
            dark.surfaces.menu.body.components().3,
            255,
            "dark menus are opaque in the opaque material"
        );
        let light = Design::light();
        assert_eq!(light.surfaces.menu.body, light.colors.popover_surface);
        assert_eq!(
            light.surfaces.menu.body.components().3,
            255,
            "light menus are opaque in the opaque material"
        );
        // The tooltip shares the panel body but keeps a tighter shadow: it is
        // one line and must not read as a panel.
        assert!(dark.surfaces.tooltip.shadow_blur < dark.surfaces.menu.shadow_blur);
    }

    #[test]
    fn staged_preview_adds_geometry_without_inventing_a_second_focus_policy() {
        let preview = Design::dark().preview;
        assert_eq!(
            preview.selection(PreviewSelectionStyle::Focused),
            PreviewSelection {
                scale: 1.0,
                lift: 0.0
            }
        );
        assert_eq!(
            preview.selection(PreviewSelectionStyle::Staged),
            PreviewSelection {
                scale: 1.06,
                lift: 7.0
            }
        );
    }

    #[test]
    fn avatar_roles_adapt_to_scheme_and_contrast() {
        let dark = Design::dark();
        let light = Design::light();
        let high = dark.with_contrast(Contrast::High);
        let dark_header = dark.avatars.for_role(AvatarRole::PersonaHeader);
        let light_header = light.avatars.for_role(AvatarRole::PersonaHeader);
        let dark_lock = dark.avatars.for_role(AvatarRole::LockHero);
        let high_header = high.avatars.for_role(AvatarRole::PersonaHeader);

        assert_eq!(dark_header.ring, dark.colors.panel_border);
        assert_eq!(
            dark_lock.ring,
            crate::colors::dark_appearance().avatars.lock_ring
        );
        assert_ne!(dark_header.default_portrait, light_header.default_portrait);
        assert_ne!(
            dark_header.default_portrait.background_top,
            dark_header.default_portrait.background_bottom
        );
        // High contrast flattens the disc gradient to the contrast-bounded subtle plane.
        assert_eq!(
            high_header.default_portrait.background_top,
            high_header.default_portrait.background_bottom
        );
        assert!(dark_header.initials_scale > 0.0);
        assert!(dark_lock.initials_scale > 0.0);

        // On photographic lock wallpapers, Light desktop scheme still uses a dark
        // overlay portrait so it does not clash with white lock-screen ink.
        let luma = |c: Color| {
            let (r, g, b, _) = c.components();
            0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)
        };
        let light_photo_lock = light.lock_colors(false).default_portrait;
        let light_solid_lock = light.lock_colors(true).default_portrait;
        assert_ne!(light_photo_lock, light_solid_lock);
        assert!(luma(light_photo_lock.background_top) < luma(light_photo_lock.foreground));
        assert!(luma(light_solid_lock.background_top) > luma(light_solid_lock.foreground));
    }

    #[test]
    fn default_portrait_contrast_holds_across_all_builtin_themes() {
        let contrast_ratio = |a: Color, b: Color| {
            let rgb = |c: Color| {
                let (red, green, blue, _) = c.components();
                tessera_theme::Rgb { red, green, blue }
            };
            rgb(a).contrast_ratio(rgb(b))
        };
        let themes = std::iter::once(None).chain(crate::themes::PRESETS.iter().map(|p| Some(p.0)));
        for theme in themes {
            for scheme in [ColorScheme::Dark, ColorScheme::Light] {
                for contrast in [Contrast::Normal, Contrast::High] {
                    let prefs = DesktopPreferences {
                        color_scheme: scheme,
                        theme: theme.map(str::to_owned),
                        contrast,
                        ..Default::default()
                    };
                    let design = Design::for_preferences(&prefs);
                    let min_ratio = if contrast == Contrast::High { 7.0 } else { 4.5 };
                    let candidates = [
                        (
                            "persona_header",
                            design.avatars.persona_header.default_portrait,
                        ),
                        ("lock_hero", design.avatars.lock_hero.default_portrait),
                        ("lock_photo", design.lock_colors(false).default_portrait),
                        ("lock_solid", design.lock_colors(true).default_portrait),
                    ];
                    for (label, p) in candidates {
                        let top = contrast_ratio(p.foreground, p.background_top);
                        let bottom = contrast_ratio(p.foreground, p.background_bottom);
                        assert!(
                            top >= min_ratio && bottom >= min_ratio,
                            "theme={theme:?} scheme={scheme:?} contrast={contrast:?} {label}: \
                             contrast top={top:.2} bottom={bottom:.2} < {min_ratio}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn type_scale_is_monotonic_with_exactly_the_spec_steps() {
        let type_scale = Design::dark().typography;
        assert_eq!(type_scale.caption, 10.0);
        assert_eq!(type_scale.footnote, 11.0);
        assert_eq!(type_scale.label, 12.0);
        assert_eq!(type_scale.body, 13.0);
        assert_eq!(type_scale.headline, 15.0);
        assert_eq!(type_scale.title, 20.0);
        assert_eq!(type_scale.hero, 24.0);
        let steps = [
            type_scale.caption,
            type_scale.footnote,
            type_scale.label,
            type_scale.body,
            type_scale.headline,
            type_scale.title,
            type_scale.hero,
        ];
        assert!(steps.windows(2).all(|pair| pair[0] < pair[1]));
        // Typography is scheme-invariant.
        assert_eq!(Design::light().typography, type_scale);
    }

    #[test]
    fn new_radii_are_present_and_scheme_invariant() {
        let dark = Design::dark();
        assert_eq!(dark.radii.chip, 16.0);
        assert_eq!(dark.radii.cell, 22.0);
        assert_eq!(dark.radii.application, 24.0);
        assert_eq!(Design::light().radii, dark.radii);
    }

    #[test]
    fn critical_and_validation_stay_in_hue_family_per_scheme() {
        let dark = Design::dark();
        let light = Design::light();
        // Same hue families, darkened so they read on light surfaces.
        let (r, g, b, a) = light.colors.critical.components();
        assert!(r > g && r > b && a == 255);
        let (r, g, b, a) = light.colors.validation.components();
        assert!(g > r && g > b && a == 255);
        assert_ne!(light.colors.critical, dark.colors.critical);
        assert_ne!(light.colors.validation, dark.colors.validation);
    }

    #[test]
    fn dark_scene_colors_match_the_compositor_palette() {
        let scene = Design::dark().scene;
        assert_eq!(scene, crate::colors::dark_appearance().scene);
        // `System` resolves through the dark arm, as in `runtime::scheme`.
        assert_eq!(Design::for_scheme(ColorScheme::System).scene, scene);
    }

    #[test]
    fn light_scene_colors_match_the_compositor_palette() {
        let scene = Design::light().scene;
        assert_eq!(scene, crate::colors::light_appearance().scene);
    }

    #[test]
    fn dock_palette_follows_the_scheme() {
        let dark = Design::dark().dock;
        let light = Design::light().dock;
        assert_eq!(
            dark.bar_surface_expanded,
            Design::dark().colors.panel_surface
        );
        assert_eq!(
            light.bar_surface_expanded,
            Design::light().colors.panel_surface
        );
        // Schemes tune dock indicators and dividers to contrast with their plate polarity.
        assert_ne!(dark.running_dot_active, light.running_dot_active);
        assert_ne!(dark.section_divider, light.section_divider);
    }
}
