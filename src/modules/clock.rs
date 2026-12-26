//! The lock surface's centred clock + date (style guide §7 "Lock surface";
//! §3's "Lock clock" type row). Stage 3 of PLAN.md.
//!
//! Copies the panel's `modules::clock` pattern (stateless module struct,
//! `view(&Theme) -> Element`, a minute-aligned `subscription()`) and its
//! testability rule verbatim: `view` reads `Local::now()` once per render
//! and hands the timestamp to a pure formatting function, so the format can
//! be unit-tested without depending on the wall clock or its timezone (see
//! the panel's `clock.rs` doc comment for the fuller rationale — the
//! "teaching note" it credits this to).
//!
//! # Layout, versus the panel's clock
//!
//! The panel's clock renders one line, `"date · time"`, sized for a 48px
//! bar. Here the two are stacked instead — a big centred clock with the
//! date on its own line below (§7: "Clock, date, temperature centred") —
//! so this module owns a small [`Column`](iced::widget::Column), not a
//! single `text!`. The temperature line (Stage 5) is **not** built here:
//! `main.rs`'s `Lockscreen::view` wraps this module's column in the outer
//! `container().center_x(Fill).center_y(Fill)` that actually centers it on
//! the lock surface, and that is also where a third sibling widget lands
//! once `modules::temperature` exists — see that function's doc comment for
//! the exact slot. This module only owns the clock and date lines' layout
//! relative to each other, never their position on the screen.
//!
//! # Type choices (recorded here for the greeter, which reuses them)
//!
//! Both lines take a type role from the theme, so family, size and weight
//! follow the selected theme:
//!
//! - **Clock**: `TypeRole::Clock` ("Lock and greeter clock") in
//!   `text.primary`. No OpenType feature is needed for tabular numerals (see
//!   libmidgard's `docs/decisions/tabular-numerals.md`). The role's tracking
//!   is **not applied**: iced 0.14 has no letter-spacing.
//! - **Date**: `TypeRole::Date` ("Lock-screen date line") in
//!   `text.secondary`, a quiet companion line, not a second focal point.
//! - **Date format**: reuses the panel's exact `"%a %d %b"` pattern (see
//!   `saola-panel/src/modules/clock.rs::format_clock`) rather than
//!   inventing a new one, per this stage's instruction to reuse the
//!   panel's formatting choices. The clock line drops the panel's
//!   `"%H:%M"` format's `"date · "` prefix (the date has its own line
//!   here) but keeps the exact same 24-hour, zero-padded shape.

use std::time::Duration;

use chrono::{DateTime, Local, Timelike};
use iced::widget::column;
use iced::{Center, Element};
use midgard::theme::TypeRole;
use midgard::widget::text::{role, TextTier};
use midgard::{Chrome, Theme};

/// The clock module's own message type, nested into `main.rs`'s outer
/// `Message` enum as `Message::Clock` — the same per-module-enum pattern
/// the panel's clock module doc comment explains (`main.rs` never inspects
/// `Tick` itself; it just unwraps the outer variant and falls through to
/// `Task::none()`, since this module has nothing to store — see `main.rs`'s
/// `update`).
#[derive(Debug, Clone)]
pub enum Message {
    Tick,
}

/// Clock module state. Empty, like the panel's: nothing to cache between
/// renders — every render reads the system clock fresh.
pub struct Clock;

impl Clock {
    /// The centred clock + date column (§7). See the module doc comment's
    /// "Layout" and "Type choices" sections for why the two lines are
    /// stacked here, and exactly which tokens each one uses.
    pub fn view(&self, theme: &Theme) -> Element<'_, Message> {
        let now = Local::now();
        column![
            role(
                theme,
                Chrome::Shell,
                TypeRole::Clock,
                TextTier::Primary,
                format_clock(now)
            ),
            role(
                theme,
                Chrome::Shell,
                TypeRole::Date,
                TextTier::Secondary,
                format_date(now)
            ),
        ]
        .align_x(Center)
        .into()
    }

    /// A tick roughly once a minute, timed to land near the wall-clock
    /// minute boundary — copied verbatim from the panel's
    /// `modules::clock::Clock::subscription` (see that function's doc
    /// comment for why recomputing the duration fresh from `Local::now()`
    /// on every call is what makes the timer self-correcting, rather than
    /// needing separate first-tick / steady-state phases). The tick
    /// carries no data; its only job is to wake the runtime so `view`
    /// re-reads the clock.
    pub fn subscription(&self) -> iced::Subscription<Message> {
        iced::time::every(duration_until_next_minute()).map(|_instant| Message::Tick)
    }
}

/// Seconds remaining until the next minute boundary (e.g. :37 past the
/// minute returns 23s). Never zero — landing exactly on the boundary
/// rounds up to a full 60s rather than arming a zero-duration timer. Copied
/// verbatim from the panel's clock module.
fn duration_until_next_minute() -> Duration {
    let seconds_into_minute = Local::now().second() as u64;
    Duration::from_secs(60 - (seconds_into_minute % 60))
}

/// The big clock line: 24-hour, zero-padded `"HH:MM"` — the same time
/// shape the panel's bar clock uses, just without its `"date · "` prefix
/// (the date is [`format_date`]'s own line here, not appended to this
/// string). Pure function of `now` — no `Local::now()` call inside — which
/// is what makes it unit-testable without depending on the system clock or
/// its timezone (see the module doc comment's testability note).
fn format_clock(now: DateTime<Local>) -> String {
    now.format("%H:%M").to_string()
}

/// The date line: short weekday, zero-padded day, short month — identical
/// to the panel's own date format (`"%a %d %b"`), reused rather than
/// invented, per this stage's instruction to reuse the panel's formatting
/// choices. Pure function of `now`, for the same reason as [`format_clock`].
fn format_date(now: DateTime<Local>) -> String {
    now.format("%a %d %b").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn formats_24_hour_time_with_zero_padding() {
        let now = Local.with_ymd_and_hms(2026, 7, 26, 9, 5, 0).unwrap();
        assert_eq!(format_clock(now), "09:05");
    }

    #[test]
    fn formats_midnight_and_noon() {
        let midnight = Local.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let noon = Local.with_ymd_and_hms(2026, 1, 1, 12, 30, 0).unwrap();
        assert_eq!(format_clock(midnight), "00:00");
        assert_eq!(format_clock(noon), "12:30");
    }

    /// The clock line never carries a date — proves the panel's `"date · "`
    /// prefix was dropped deliberately (see the module doc comment), not
    /// forgotten.
    #[test]
    fn clock_line_has_no_date_prefix() {
        let now = Local.with_ymd_and_hms(2026, 7, 26, 14, 5, 0).unwrap();
        assert_eq!(format_clock(now), "14:05");
    }

    #[test]
    fn formats_short_weekday_day_and_month() {
        let now = Local.with_ymd_and_hms(2026, 7, 26, 14, 5, 0).unwrap();
        assert_eq!(format_date(now), "Sun 26 Jul");
    }

    #[test]
    fn pads_single_digit_day() {
        let now = Local.with_ymd_and_hms(2026, 1, 5, 9, 3, 0).unwrap();
        assert_eq!(format_date(now), "Mon 05 Jan");
    }
}
