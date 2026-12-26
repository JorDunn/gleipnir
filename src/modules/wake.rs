//! The wake: the avatar, name and password field fade in when the lock surface
//! wakes, with the theme's `motion.wake` duration, easing and start scale.
//!
//! **Drawing only.** Nothing here is part of the reveal state machine, and
//! nothing here sees input, the password or an attempt. The prompt is there,
//! focused and accepting keys, from the first frame; only its paint changes.
//!
//! iced 0.14 cannot set the opacity of a whole subtree. So the opacity goes
//! into the colors the prompt is painted with ([`faded`]), and the scale is a
//! transformation around the finished prompt ([`scaled`]).

use std::time::{Duration, Instant};

use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Rectangle, Size, Transformation, Vector};
use midgard::theme::BEHAVIOUR;
use midgard::{motion, Theme};

/// How often the fade takes a step: the style guide's cadence for every
/// animated shell surface.
pub const FRAME: Duration = Duration::from_millis(BEHAVIOUR.frame as u64);

/// The eased progress of a wake that began at `started`: 0 at its start, 1
/// from its end on, and 1 when there is no wake.
///
/// It is worked out from the clock each time `view` is built, not counted in
/// ticks. So a missed tick only skips a step: whatever builds the view next gets
/// the right opacity. The view is built after messages, not on every redraw
/// (`iced_sessionlock` redraws the interface it has), and a fade frame and the
/// prompt's one-second tick are both messages.
/// The duration is read from the current theme, so it is 0 (an instant wake)
/// under reduced motion, also when that is switched on during a fade.
pub fn progress(theme: &Theme, started: Option<Instant>, now: Instant) -> f32 {
    let Some(started) = started else {
        return 1.0;
    };
    let wake = theme.motion.wake;
    let elapsed = now.saturating_duration_since(started);
    motion::ease(wake.easing, motion::fraction(elapsed, wake.duration))
}

/// The prompt's scale at this point of the wake: from `motion.wake.scale` up
/// to 1.
pub fn scale(theme: &Theme, progress: f32) -> f32 {
    let from = theme.motion.wake.scale;
    from + (1.0 - from) * progress
}

/// A copy of `theme` whose shell colors have `opacity` times their alpha: the
/// colors the prompt's styles read. The theme's values and helpers stay what
/// draws the prompt; only their transparency changes.
///
/// A color that the prompt starts to use has to be added here, or it shows at
/// full opacity during the fade.
pub fn faded(theme: &Theme, opacity: f32) -> Theme {
    let mut theme = theme.clone();
    let shell = &mut theme.shell;
    for color in [
        &mut shell.surface.sunken,
        &mut shell.text.primary,
        &mut shell.text.secondary,
        &mut shell.text.tertiary,
        &mut shell.text.placeholder,
        &mut shell.text.disabled,
        &mut shell.fill.subtle,
        &mut shell.control.border,
        &mut shell.interaction.focus,
        &mut shell.interaction.text_highlight,
        &mut shell.status.danger,
    ] {
        let alpha = f32::from(color.a) * opacity.clamp(0.0, 1.0);
        *color = color.with_alpha(alpha.round() as u8);
    }
    theme
}

/// `content`, drawn at `scale` around its own center.
///
/// The wrapper is transparent to everything but drawing: it has the content's
/// widget state and layout, so wrapping changes neither the widget tree (the
/// password field keeps its focus and cursor) nor where input lands.
pub fn scaled<'a, Message: 'a>(content: Element<'a, Message>, scale: f32) -> Element<'a, Message> {
    Element::new(Scaled { content, scale })
}

/// The transformation that scales by `scale` and leaves the center of
/// `bounds` where it is.
fn around_center(bounds: Rectangle, scale: f32) -> Transformation {
    let center = bounds.center();
    Transformation::translate(center.x, center.y)
        * Transformation::scale(scale)
        * Transformation::translate(-center.x, -center.y)
}

/// The widget behind [`scaled`]. iced's own `Float` does not do this: it only
/// scales up.
struct Scaled<'a, Message> {
    content: Element<'a, Message>,
    scale: f32,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Scaled<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;

        let content = self.content.as_widget();
        if self.scale == 1.0 {
            content.draw(tree, renderer, theme, style, layout, cursor, viewport);
        } else {
            let transformation = around_center(layout.bounds(), self.scale);
            renderer.with_transformation(transformation, |renderer| {
                content.draw(tree, renderer, theme, style, layout, cursor, viewport);
            });
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, iced::Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{Point, Vector};
    use midgard::theme::{Mode, ResolveOptions, ThemeFile, INDEX_TOML};
    use midgard::{style, Chrome};

    fn built_in_themes() -> [Theme; 4] {
        [
            Theme::index(Mode::Light),
            Theme::index(Mode::Dark),
            Theme::classic(Mode::Light),
            Theme::classic(Mode::Dark),
        ]
    }

    #[test]
    fn progress_runs_over_the_themes_duration_with_its_easing() {
        for theme in built_in_themes() {
            let wake = theme.motion.wake;
            let start = Instant::now();
            let at = |ms: u32| {
                progress(
                    &theme,
                    Some(start),
                    start + Duration::from_millis(u64::from(ms)),
                )
            };
            assert_eq!(at(0), 0.0);
            assert_eq!(at(wake.duration / 2), motion::ease(wake.easing, 0.5));
            assert!(at(wake.duration - 1) < 1.0);
            assert_eq!(at(wake.duration), 1.0);
            assert_eq!(at(wake.duration * 10), 1.0);
        }
    }

    #[test]
    fn reduced_motion_is_an_instant_wake() {
        let file = ThemeFile::from_toml_str(INDEX_TOML).expect("the built-in theme");
        let options = ResolveOptions {
            mode: Mode::Dark,
            reduce_motion: true,
        };
        let theme = Theme::resolve(&file, options).expect("the built-in theme");
        let now = Instant::now();
        assert_eq!(progress(&theme, Some(now), now), 1.0);
        assert_eq!(scale(&theme, 0.0), 1.0);
    }

    #[test]
    fn no_wake_is_a_finished_one() {
        let theme = Theme::index(Mode::Light);
        assert_eq!(progress(&theme, None, Instant::now()), 1.0);
    }

    #[test]
    fn the_scale_goes_from_the_themes_to_one() {
        for theme in built_in_themes() {
            assert_eq!(scale(&theme, 0.0), theme.motion.wake.scale);
            assert_eq!(scale(&theme, 1.0), 1.0);
        }
    }

    #[test]
    fn scaling_keeps_the_center_in_place() {
        let bounds = Rectangle::new(Point::new(100.0, 50.0), Size::new(200.0, 80.0));
        let scaled = bounds * around_center(bounds, 0.5);
        assert_eq!(scaled.center(), bounds.center());
        assert_eq!(scaled.size(), Size::new(100.0, 40.0));
        assert_eq!(
            scaled.position() - bounds.position(),
            Vector::new(50.0, 20.0)
        );
    }

    /// Everything the prompt paints, read through the same helpers the view
    /// uses, vanishes at opacity 0 and is untouched at 1.
    #[test]
    fn a_faded_theme_fades_every_color_of_the_prompt() {
        use iced::widget::text_input::Status;
        let statuses = [
            Status::Active,
            Status::Hovered,
            Status::Focused { is_hovered: false },
            Status::Disabled,
        ];
        for theme in built_in_themes() {
            assert_eq!(faded(&theme, 1.0), theme);

            let gone = faded(&theme, 0.0);
            let iced_theme = iced::Theme::Dark;
            let prompt = style::text_input::prompt(&gone, Chrome::Shell);
            let rejected = style::text_input::prompt_rejected(&gone, Chrome::Shell);
            for status in statuses {
                for field in [prompt(&iced_theme, status), rejected(&iced_theme, status)] {
                    let iced::Background::Color(background) = field.background else {
                        panic!("a flat field fill");
                    };
                    for color in [
                        background,
                        field.border.color,
                        field.icon,
                        field.placeholder,
                        field.value,
                        field.selection,
                    ] {
                        assert_eq!(color.a, 0.0, "{status:?}");
                    }
                }
            }
            let disc = style::container::disc(&gone, Chrome::Shell)(&iced_theme);
            assert_eq!(disc.text_color.map(|c| c.a), Some(0.0));
            let Some(iced::Background::Color(background)) = disc.background else {
                panic!("a flat disc fill");
            };
            assert_eq!(background.a, 0.0);
            let ground = gone.ground(Chrome::Shell);
            assert_eq!(ground.text.primary.a, 0);
            assert_eq!(ground.text.tertiary.a, 0);
            assert_eq!(ground.status.danger.a, 0);
        }
    }
}
