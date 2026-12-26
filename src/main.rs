//! gleipnir — the session locker for the Saola desktop.
//!
//! A single binary crate (an app, not a library — no workspace), mirroring
//! saola-panel's layout. It speaks **ext-session-lock-v1** via
//! `iced_sessionlock` (the waycrate sibling of the panel's `iced_layershell`
//! binding), authenticates through PAM, and is styled per the design
//! system's style guide (libmidgard, `design/MIDGARD-STYLE-GUIDE.md`,
//! "Lock"). See `PLAN.md`'s Architecture
//! section for the full state machine and the binding security rules
//! (unlock-edge, panic surface, secret hygiene) that every later stage must
//! hold to.
//!
//! # Stage 1: crate skeleton only
//!
//! Stage 1 wired up the dependency set and module layout without touching
//! Wayland at all — `main` was a stub that printed the crate version and
//! exited.
//!
//! # Stage 2: session-lock proof — ink on every output
//!
//! This stage replaces that stub with the real `iced_sessionlock`
//! application. There is still no reveal-flow UI (Stage 4) or wallpaper
//! (Stage 3): every output shows a solid ink surface, painted from
//! `libmidgard`'s `style::container::surface` helper for `Chrome::Shell`
//! (never a hardcoded hex): the shell ground of the selected theme.
//!
//! ## How `iced_sessionlock` differs from the panel's `iced_layershell`
//!
//! Both are waycrate/exwlshelleventloop bindings for iced 0.14, but their
//! `build_pattern` shapes differ in one way worth knowing before touching
//! this file: the panel is an `iced_layershell::build_pattern::daemon`
//! (arbitrarily many named surfaces, spawned and torn down at runtime,
//! tracked in a `HashMap<window::Id, SurfaceRole>` — see saola-panel's
//! `main.rs`). A session lock has no such need: `ext-session-lock-v1`
//! surfaces are managed entirely by the underlying `sessionlockev` crate —
//! it enumerates the compositor's outputs itself and opens (or later closes,
//! on hotplug) one lock surface per output automatically, each getting its
//! own `iced::window::Id` under the hood (`sessionlockev`'s `OutputHandler`
//! impl: `new_output`/`output_destroyed`, verified in
//! `sessionlockev-0.19.1/src/lib.rs`). So `iced_sessionlock::application(..)`
//! is the *single-program, N-surfaces-for-free* builder: our `view` is
//! called once per output with that output's `window::Id`, exactly like the
//! daemon's per-surface `view`, but we never spawn or track a surface
//! ourselves — "on every output" falls out of just implementing `view`
//! once. Multi-monitor correctness for Stage 2 is therefore mostly "don't
//! assume there's only one call to `view`", which the code below already
//! satisfies by not caching or indexing on the window id at all.
//!
//! ## Scale (Jordan's 1.5-scale display)
//!
//! Also handled below the level this file operates at: `sessionlockev`
//! binds `wp_fractional_scale_v1` per surface and feeds every
//! `PreferredScale` event into `iced_sessionlock`'s own per-window `State`
//! (`iced_sessionlock-0.19.1/src/multi_window/state.rs`), which recomputes
//! the render viewport from the compositor-reported scale on every change —
//! there is no fixed/assumed 1.0 anywhere in that path. Nothing in this
//! file measures pixels or reads a scale factor itself (the ink surface is
//! `Fill`/`Fill`, not a fixed size), so it inherits that correctness for
//! free; the nested-niri test procedure below is what actually exercises it
//! against niri's own advertised scale.
//!
//! ## The unlock-edge rule (Architecture, PLAN.md — binding)
//!
//! `#[to_session_message]` (below, on [`Message`]) always appends a
//! `Message::UnLock` variant and generates
//! `impl TryInto<iced_sessionlock::actions::UnLockAction> for Message`; the
//! runtime intercepts a literal `Message::UnLock` (wherever it comes from —
//! a widget message, a subscription, a `Task`) and asks the compositor to
//! unlock *before* that message would ever reach [`Lockscreen::update`]
//! again (see `iced_sessionlock`'s `multi_window::update` and `run_action`:
//! both `match message.try_into() { Ok(action) => { *should_exit = true; ..
//! } Err(message) => .. }`). That interception is the *only* place unlock
//! actually happens; nothing in this crate calls into `sessionlockev`'s
//! unlock API directly. Our job is narrower and stricter: control which
//! code paths are even capable of producing that literal `Message::UnLock`
//! value. Today (Stage 2) there are deliberately zero such paths in a
//! default build — Stage 4 adds the first real one (PAM-ok). The only
//! *other* one, ever, is the `dev-unlock` cargo feature below: every trace
//! of it — the `Message::DevUnlockEscapePressed` variant, the subscription
//! that can produce it, and the `update` arm that turns it into
//! `Message::UnLock` — is `#[cfg(feature = "dev-unlock")]`, which is never
//! in `default-features` (see `Cargo.toml`) and must never be enabled in a
//! release build. See "Nested-niri testing" in this repo's `CLAUDE.md` for
//! how to actually exercise it.
//!
//! # Stage 3: wallpaper, clock, date
//!
//! This stage layers the §7 lock surface's "at rest" content onto Stage 2's
//! bare ink: a cover-fit wallpaper (config-driven, ink fallback when unset,
//! unreadable, or undecodable — see `wallpaper::load`) with the centred
//! clock + date (`modules::clock`) on top. The reveal flow (avatar → name →
//! password) and the temperature slot are still out of scope (Stages 4 and
//! 5).
//!
//! `view` now layers three things, back to front, with `iced::widget::
//! stack!` (see that macro's doc comment: "the first element is the base
//! layer... every consecutive element is rendered on top, on its own
//! layer"):
//!
//!   1. The Stage 2 ink container — unconditional, always the bottom layer.
//!      This is the wallpaper's fallback, not a conditional "else" branch:
//!      if the wallpaper image fails to decode, iced's own raster pipeline
//!      silently draws nothing for it (verified against
//!      `iced_tiny_skia-0.14.0/src/raster.rs`'s `Pipeline::draw`: `let
//!      Ok(image) = cache.allocate(handle) else { return; };` — no panic,
//!      no visible error, just "this layer contributed nothing"), so the
//!      ink underneath shows through automatically. This is exactly the
//!      "never an error state" fallback Architecture asks for, and it
//!      falls out of the layering rather than needing an if/else in this
//!      function.
//!   2. The wallpaper image, only when `self.wallpaper` is `Some` (config
//!      set a path *and* `wallpaper::load` decoded it at boot — see the
//!      "Post-Stage-3" section below for the full story on *when* this
//!      layer actually becomes visible, which is not necessarily the very
//!      first frame). `ContentFit::Cover` crops to fill the whole output
//!      without distorting the image (verified against
//!      `iced_core-0.14.0/src/content_fit.rs`'s `ContentFit::fit` and
//!      `iced_widget-0.14.2/src/image.rs`'s `draw`, which clips the drawn
//!      region to the widget's own layout bounds — cover-fit never bleeds
//!      into a neighboring output's surface).
//!   3. The centred clock/date column (`modules::clock`), wrapped in a
//!      `container().center_x(Fill).center_y(Fill)` — the thing that
//!      actually centers it on the surface; the module itself only lays
//!      out the two lines relative to each other (see `modules::clock`'s
//!      doc comment). **This is the temperature slot's home**: Stage 5
//!      adds `modules::temperature` as a sibling `push`ed onto the same
//!      `column!` this container wraps, once that module exists. Nothing
//!      is drawn for temperature yet — an empty slot in a `column!` isn't
//!      a widget, so "renders nothing until Stage 5" needs no placeholder
//!      code at all.
//!
//! # Post-Stage-3: why the wallpaper needed a second fix, and what it is
//!
//! Stage 3 shipped with a **known gap**: a configured wallpaper never
//! rendered — confirmed `wallpaper.is_some()` at boot, confirmed the
//! `image()` push branch executed every frame, yet the surface stayed
//! plain ink indefinitely in that stage's (short, repeatedly-restarted)
//! nested-niri tests. A follow-up diagnostic pass reproduced it live and
//! read the actual `iced_wgpu` 0.14 source (not guessed) to find two
//! separate, stacked causes, both in `iced_wgpu-0.14.0/src/image/cache.rs`:
//!
//! 1. `image::Handle::from_path`/`from_bytes` are decoded **off-thread**:
//!    the renderer's normal per-frame draw path (`load_image`, used by
//!    `measure_image` and `upload_raster`) kicks off a background
//!    `Worker::load(handle)` the first time it sees such a handle and draws
//!    *nothing* that frame — except for `Handle::Rgba`, which that same
//!    function special-cases as synchronous ("since it's very cheap").
//! 2. Independently, the GPU texture **upload** itself
//!    (`Cache::upload_raster`) is *also* asynchronous whenever the decoded
//!    RGBA buffer is ≥ 2 MiB (`MAX_SYNC_SIZE`) — true of essentially any
//!    real wallpaper, regardless of handle variant.
//!
//! A normal windowed iced app never notices either of these: it keeps
//! requesting frames continuously, so a later frame (milliseconds away)
//! picks up whatever finished decoding/uploading in the background. This
//! crate's lock surface does not — `iced_sessionlock` only requests a
//! redraw when a widget asks for one, and (before Stage 4's reveal-flow
//! listener exists) this crate's only recurring ask is the clock's
//! *minute-aligned* tick. **Confirmed live** (nested niri, screenshots —
//! see `.claude/handoffs/handoff_stage_3.md`'s addendum): switching
//! `wallpaper::load` to build `Handle::from_rgba` (fixing cause 1, the
//! decode) is what actually ships here, and it made the wallpaper render
//! *reliably* — every live test showed it appear correctly, cover-fit, no
//! corruption — but only at the *next* event, i.e. up to ~60 seconds after
//! the lock surface appears, bounded by cause 2 (the still-async GPU
//! upload) plus the clock tick being the only thing currently waking the
//! surface up. That's a large, honest improvement over Stage 3's "never"
//! but not instant, so two further fixes were tried to close the remaining
//! gap — **both tested live, neither shipped**, because neither worked:
//!
//! - Building `iced_sessionlock` with its `unconditional-rendering` feature
//!   (its docs suggest it forces continuous redraws) made **no measurable
//!   difference**: reading `multi_window.rs::handle_normal_dispatch` shows
//!   it early-returns whenever there are no pending events/messages, so the
//!   feature's "always request `NextFrame`" branch never even runs on a
//!   surface with zero input. Confirmed empirically by two independent live
//!   tests (with and without the feature, otherwise identical) both showing
//!   the wallpaper appear at the exact clock-tick boundary, never sooner.
//! - Returning an initial `Task` from `boot` that calls iced's own
//!   documented `iced::widget::image::allocate(handle)` (whose docs promise
//!   "the guarantee that using a Handle will draw... immediately in the
//!   next frame") also made **no measurable difference** live, despite
//!   being the API iced 0.14 ships specifically for this. The most likely
//!   cause, reading `iced_sessionlock-0.19.1/src/multi_window.rs`'s
//!   `run_action`: its `Action::Image::Allocate` handler resolves the
//!   `Task` by reaching into `window_manager.iter_mut().next()`, which can
//!   still be empty this early (`boot` runs before `sessionlockev` has
//!   necessarily registered any output's lock surface) — if so, the
//!   callback is silently never invoked and the `Task` never resolves, no
//!   error either. This is a plausible `iced_sessionlock` limitation worth
//!   raising upstream, not chased further here (confirming the exact
//!   internal race was out of this diagnostic's scope; the point is it does
//!   not help in practice, so it isn't shipped).
//!
//! Net result shipped in `wallpaper.rs`: `Handle::from_rgba` only. The
//! "never renders" bug is fixed; the residual "ink for up to a minute" edge
//! is real but bounded, self-healing, and — being plain ink — indistinguishable
//! from "no wallpaper configured," which is exactly the fallback Architecture
//! already asks for. Stage 4's reveal-flow listener (any click/keypress)
//! will shrink that window to "however long before the user's first
//! interaction" for free, once it lands, without this file needing to
//! change.
//!
//! **Post-Stage-7 closure of the residual gap: the warm-up ticks.** The
//! remaining "ink until the next event" window is now closed directly: when
//! `Message::WallpaperLoaded` delivers a handle, `update` arms a short-lived
//! burst of sub-second redraw ticks ([`WALLPAPER_WARMUP_FRAMES`] ×
//! [`WALLPAPER_WARMUP_INTERVAL`], via the same `iced::time::every`
//! subscription machinery the clock uses). Each tick's message wakes
//! `iced_sessionlock`'s dispatch loop — the exact mechanism the clock tick
//! was already (accidentally) providing once a minute — so the frame that
//! kicks off cause 2's async GPU upload and the frame that finally draws
//! the uploaded texture both happen within about a second of the decode
//! finishing, instead of at the next minute boundary. The burst then
//! disarms itself (the subscription is only returned while the counter is
//! non-zero), so an at-rest surface still wakes only once a minute after
//! the first second or so of its life.

//! # Stage 4: PAM authentication + the reveal flow
//!
//! The security core lands here. Almost all of it is in two new modules —
//! `auth` (the `Authenticator` trait and its PAM implementation) and
//! `modules::reveal` (the state machine) — and this file's job is only to
//! wire them to iced. Read those two modules' doc comments before this
//! section; in particular, `modules::reveal`'s explains why its `update`
//! returns a plain `Effect` value instead of an `iced::Task`.
//!
//! **The unlock edge (Architecture's binding rule).** The whole point of
//! that `Effect` design is this function, in `Lockscreen::update`:
//!
//! ```ignore
//! Effect::Unlock => Task::done(Message::UnLock),
//! ```
//!
//! That single arm is the only non-`dev-unlock` code in this crate that
//! constructs a literal `Message::UnLock`, which (per the Stage 2 section
//! above) is the only thing `iced_sessionlock`'s runtime turns into an
//! actual `ext-session-lock-v1` unlock request. It is reachable only when
//! `modules::reveal`'s state machine returns `Effect::Unlock`, which happens
//! only for `(State::Authenticating, Message::Finished { attempt, outcome:
//! Outcome::Authenticated })` **with `attempt` still the attempt that
//! machine is running** (the M-3 stale-attempt guard — see
//! `modules::reveal::AttemptId`), which in turn requires an
//! `auth::Outcome::Authenticated` — a value `auth::PamAuthenticator::run_pam`
//! constructs in exactly one place, after both `pam_authenticate` *and*
//! `pam_acct_mgmt` returned success. `grep -rn 'Message::UnLock' src/` shows
//! the complete list: the `TryInto` interception arm, this arm, and the
//! `#[cfg(feature = "dev-unlock")]` arm below.
//!
//! **What this file contributes to that guard.** The `Effect::Authenticate`
//! arm below carries the attempt id from the state machine into the
//! `Message::Finished` it builds when the future resolves, and copies it
//! verbatim. That is the only place an id crosses this file, and it must
//! stay a copy: an id minted or altered here would let an answer from a
//! conversation the user abandoned pass for a live one.
//!
//! **Layering.** `view` gains one layer and one conditional sibling.
//! Between the wallpaper and the centred content there is now a style guide
//! §2 scrim, always present and switching kind with the state: the
//! `scrim.lock_rest` gradient for "Lock / greeter at rest", and the flat
//! `scrim.lock_awake` for "Lock / greeter awake (prompt shown)". (Until
//! `libmidgard` had a helper for the gradient, this crate drew the awake
//! scrim only.) The reveal
//! stack itself is pushed into the same centred `column!` the clock lives
//! in, below the date, which is also where Stage 5's temperature line goes.
//!
//! **Subscriptions.** Both halves of the `dev-unlock` split now batch three
//! things: the clock's minute tick, the reveal flow's own idle-timeout tick
//! (present only while revealed — see `modules::reveal::Reveal::
//! subscription`), and a global event listener that turns any click, tap or
//! keypress into a `modules::reveal::Message`. That listener deliberately
//! ignores the event `Status`: iced's `text_input` *captures* Escape without
//! publishing anything, so a status-filtered listener would never see the
//! Escape that dismisses the prompt.
//!
//! One consequence worth knowing before a nested test: with `dev-unlock`
//! enabled, Escape reaches *both* listeners — it dismisses the prompt **and**
//! unlocks. That is fine for what the feature is for, and it is why the
//! real-PAM nested procedure in this stage's handoff runs without it.
//!
//! # Stage 5: the temperature line
//!
//! `modules::temperature` is the last §7 centred-stack element (Architecture:
//! "clock, date, temperature centred; nothing else at rest"). It slots in as
//! a third sibling in the same `column!` the clock's date line already lives
//! in — below the date, above the reveal stack — and only when
//! `Temperature::view` returns `Some` (unconfigured or fetch-failed both
//! mean "render nothing", per that module's doc comment).
//!
//! The one change of note here: [`Lockscreen::boot`] now returns
//! `(Self, Task<Message>)` instead of a bare `Self`. `iced_sessionlock`'s
//! `application` builder accepts either (see its `IntoBoot` trait) — a bare
//! `State` is sugar for `(State, Task::none())`. This crate needed the
//! two-element form for the first time here, to carry `modules::temperature`'s
//! boot-time fetch (Architecture: "fetch at startup") as an honest `Task`
//! rather than inventing a fake "first tick" inside the subscription, the
//! way `modules::clock`'s minute-aligned timer would have to if it, too,
//! needed an immediate first fire. See `modules::temperature`'s doc comment
//! for why returning a `Task` from `boot` does not delay the first frame.
//!
//! # Stage 7: fixes, session wiring, docs, release prep
//!
//! Stage 6's security review (`docs/REVIEW-v0.1.md`) found two must-fix
//! findings that touch this file.
//!
//! **H-1 — the wallpaper decode moves off `boot`'s synchronous path.** The
//! review traced `iced_sessionlock`'s own source and confirmed `boot()` runs
//! *before* the `ext_session_lock_manager_v1.lock` request is ever sent to
//! the compositor — so `boot`'s old synchronous `wallpaper::load(path)` call
//! (a filesystem read plus a full image decode, up to tens of MiB for a real
//! wallpaper) kept the *unlocked* desktop on screen for its entire duration,
//! not just "the lock surface was late". `boot` now constructs `Lockscreen`
//! with `wallpaper: None` (this crate's existing ink fallback — already the
//! correct "not loaded yet" visual) and returns the decode as a `Task`,
//! batched alongside the temperature module's boot-time fetch; the result
//! lands via the new `Message::WallpaperLoaded` arm below. See
//! `wallpaper::load_task`'s doc comment for the dispatch pattern (copied from
//! `auth::PamAuthenticator::authenticate`) and this file's `Message` doc
//! comment for the hand-written `Debug` this required. The avatar resolve and
//! `Account::current` stay synchronous and in `boot`, deliberately — the
//! review considered moving them too and accepted leaving them (an avatar
//! file is small; `Account::current`'s NSS call is instant on this machine's
//! `files`-only `nsswitch.conf` — see the review's H-1 write-up).
//!
//! **M-1 — `dev-unlock` cannot silently reach a release build.** The
//! `compile_error!` guard below turns the prose-only "never in a release
//! build" rule (`CLAUDE.md`) into a compile failure for
//! `--release --features dev-unlock` specifically, while leaving
//! `cargo run --features dev-unlock` (the nested-niri workflow this feature
//! exists for) untouched — see the guard's own doc comment for the
//! `debug_assertions` reasoning.
//!
//! Everything else Stage 7 touched (the real PAM policy, session wiring,
//! `README.md`) lives outside `src/` — see `docs/REVIEW-v0.1.md` and this
//! stage's handoff for the full account, including the findings deliberately
//! deferred rather than fixed.

mod auth;
mod config;
mod modules;
mod wallpaper;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use iced::widget::{column, container, image, stack, Space};
use iced::{Center, ContentFit, Element, Fill, Task};
use iced_sessionlock::application;
use iced_sessionlock::to_session_message;
use midgard::live::{AppearanceEvent, WatchOptions};
use midgard::{style, to_iced_theme, Chrome, Theme};

use modules::reveal::{Effect, Reveal};
use modules::temperature::{Coordinates, Temperature};
use modules::wake;

// M-1 (docs/REVIEW-v0.1.md, must-fix): nothing in the type system stopped
// `cargo build --release --features dev-unlock`, which would ship a
// password-free Escape unlock — exactly the opposite of the unlock-edge
// rule this crate's whole design exists to guarantee (`CLAUDE.md`). This
// turns the old prose-only "never in a release build" rule into a compile
// failure. `debug_assertions` is on for the `dev` profile (which is what
// `cargo run`/`cargo build`/`cargo test --features dev-unlock` all use — the
// nested-niri workflow this feature exists for, see `CLAUDE.md`'s testing
// procedure) and off for `--release`, so this permits exactly the builds
// that must work and hard-fails the one that must never happen.
#[cfg(all(feature = "dev-unlock", not(debug_assertions)))]
compile_error!(
    "the dev-unlock feature adds a password-free unlock edge and must never be \
     compiled into a release build — see CLAUDE.md's unlock-edge rule"
);

/// How many post-load redraw ticks `Message::WallpaperLoaded` arms, and how
/// far apart they fire. See the module doc comment's "warm-up ticks"
/// section: the decoded wallpaper's GPU upload is asynchronous (≥ 2 MiB
/// RGBA — true of any real wallpaper), and `iced_sessionlock` only renders
/// when a message wakes it, so without these the uploaded texture sat
/// invisible until the clock's next minute tick. Ten ticks 100 ms apart is
/// deliberately generous — the upload itself takes milliseconds; the extra
/// ticks only cost a few no-op frames on a surface that just appeared —
/// and the subscription disarms itself when the counter runs out
/// (`Lockscreen::always_on_subscriptions`). The interval, not the count, is
/// what bounds how soon the image can appear after the load resolves; with
/// `wallpaper.rs`'s decoded-pixel cache making the load itself fast, that
/// bound is the dominant share of the visible delay, hence 100 ms.
const WALLPAPER_WARMUP_FRAMES: u8 = 10;
const WALLPAPER_WARMUP_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

fn main() -> iced_sessionlock::Result {
    application(Lockscreen::boot, Lockscreen::update, Lockscreen::view)
        .theme(Lockscreen::theme)
        .subscription(Lockscreen::subscription)
        .run()
}

/// The lockscreen's whole state. Stage 3 adds the wallpaper handle and the
/// (stateless) clock module; the reveal-flow state Stage 4 needs is still
/// absent. `theme` is kept on `Lockscreen` rather than read fresh in `view`:
/// it is loaded at boot (see [`load_theme`]) and after that replaced only by
/// [`follow_theme`].
struct Lockscreen {
    theme: Arc<Theme>,
    /// Whether to watch for theme changes ([`midgard::live::subscription`]).
    ///
    /// `false` until [`Message::Started`]. `iced_sessionlock` starts the
    /// subscriptions it gets from the first `subscription()` call *before* it
    /// asks the compositor to lock, and the watcher reads the theme files on
    /// the calling thread when it starts. A `Task` from `boot` has no such
    /// problem: its message is handled in the event loop, which starts after
    /// the lock request. So the watcher can neither delay nor prevent the lock.
    follows_theme: bool,
    /// The §7 wallpaper ground. Starts `None` at `Self::boot` (Stage 7,
    /// H-1: the decode must not run before the compositor is asked to
    /// lock) and is filled in later by `Message::WallpaperLoaded`, once
    /// `wallpaper::load_task`'s future resolves. `None` also covers every
    /// ordinary failure case `wallpaper::load` documents (unset,
    /// unreadable, undecodable): "draw ink instead" either way, the same
    /// no-error-state fallback Architecture asks for — `view` doesn't need
    /// to (and shouldn't) tell "not loaded yet" apart from "never going to
    /// load".
    wallpaper: Option<image::Handle>,
    /// Redraw ticks left in the post-load warm-up burst (see the
    /// [`WALLPAPER_WARMUP_FRAMES`] doc comment). Zero — the steady state —
    /// means the warm-up subscription is not armed at all.
    wallpaper_warmup: u8,
    /// The centred clock + date module (Stage 3, `modules::clock`).
    /// Stateless — see that module's doc comment — kept as a field only
    /// for the same module-uniformity reason the panel keeps its own empty
    /// `Clock` field alongside modules that do carry state.
    clock: modules::clock::Clock,
    /// The reveal flow's whole state machine (Stage 4,
    /// `modules::reveal`) — unlike the clock this one very much carries
    /// state, and it is the only thing in this crate that can authorize an
    /// unlock. See this file's Stage 4 doc section.
    reveal: Reveal,
    /// When the running wake fade began (`modules::wake`); `None` at rest and
    /// once the fade is over, which disarms its frame timer. Drawing only: the
    /// state machine never sees it, and input does not wait for it.
    wake_started: Option<Instant>,
    /// The §7 temperature line (Stage 5, `modules::temperature`). Carries
    /// its configured coordinates (or none) and the last successfully
    /// fetched reading, if any — see that module's doc comment.
    temperature: Temperature,
}

impl Lockscreen {
    /// Boot. `config::LockscreenConfig::load()` is the crate's one settings
    /// read for the whole process (Architecture: no live reload). It runs
    /// before the session is locked, so it never fails and waits only a
    /// bounded time: see `config`'s module documentation.
    ///
    /// `wallpaper`, `avatar` (Stage 4), and — since this stage — the
    /// temperature module's `latitude`/`longitude` are now all consumed
    /// here; there is no longer a config field this function reads and then
    /// drops (see the Stage 3/4 handoffs for why that was deliberate at the
    /// time, not an oversight). Stage 5 extends *this* function rather than
    /// calling `LockscreenConfig::load()` a second time somewhere else,
    /// keeping "read once at startup" literally true.
    ///
    /// Note what is resolved here rather than lazily in `view`/`update`:
    /// the account (`getpwuid_r`), the avatar (config path → `~/.face` →
    /// initials disc), and the PAM authenticator. All three are cheap, all
    /// three touch the filesystem or libc, and none of them may run on the
    /// UI thread once the surface is up.
    ///
    /// The theme and mode come from `~/.config/midgard/theme.toml`, read here
    /// for the first frame (see [`load_theme`]) and followed from
    /// [`Message::Started`] on.
    ///
    /// Returns `(Self, Task<Message>)`, not a bare `Self` — see this file's
    /// Stage 5 doc section for why: `modules::temperature`'s boot-time fetch
    /// needs an honest `Task` to run, and `iced_sessionlock`'s `IntoBoot`
    /// trait is what accepts the two-element form.
    fn boot() -> (Self, Task<Message>) {
        let config = config::LockscreenConfig::load();

        let account = auth::Account::current();
        // The real authenticator. Behind an `Arc<dyn Authenticator>` so
        // `modules::reveal`'s tests can put a fake in its place — the whole
        // reason `auth.rs` defines a trait (Architecture's testing
        // strategy). A greeter would build one of these per offered user.
        let authenticator = Arc::new(auth::PamAuthenticator::for_account(&account));

        Self::with_settings(config, account, authenticator)
    }

    /// The rest of [`Self::boot`], with what it reads from the system passed
    /// in, so that a test can start the app on settings of its own and with a
    /// fake authenticator.
    fn with_settings(
        config: config::LockscreenConfig,
        account: auth::Account,
        authenticator: Arc<dyn auth::Authenticator>,
    ) -> (Self, Task<Message>) {
        let avatar = modules::reveal::resolve_avatar(config.avatar.as_deref(), &account);

        let coordinates = Coordinates::from_config(config.latitude, config.longitude);
        let temperature = Temperature::new(coordinates);
        // The boot-time fetch (Architecture: "fetch ... at startup"). Built
        // from the same `Effect -> Task` translation `update` uses below
        // (`temperature_task`), so there is exactly one place that knows how
        // to turn a `temperature::Effect` into an `iced::Task`.
        let initial_fetch = temperature_task(temperature.boot());

        // Stage 7 (H-1, docs/REVIEW-v0.1.md): the wallpaper is no longer
        // decoded here, synchronously — see this file's Stage 7 doc section
        // and `wallpaper::load_task`'s doc comment for why running that
        // decode before `iced_sessionlock` has even asked the compositor to
        // lock was a real exposure window, not just a cosmetic delay. `None`
        // path configured means nothing to load, so no `Task` is scheduled
        // for it at all — matching the old `and_then`'s short-circuit.
        let wallpaper_task = match config.wallpaper {
            Some(path) => Task::perform(wallpaper::load_task(path), Message::WallpaperLoaded),
            None => Task::none(),
        };

        let lockscreen = Self {
            theme: load_theme(None),
            follows_theme: false,
            wallpaper: None,
            wallpaper_warmup: 0,
            clock: modules::clock::Clock,
            reveal: Reveal::new(account, avatar, authenticator, Instant::now()),
            wake_started: None,
            temperature,
        };
        let started = Task::done(Message::Started);
        (
            lockscreen,
            Task::batch([initial_fetch, wallpaper_task, started]),
        )
    }

    /// Bridges our `midgard::Theme` into the `iced::Theme` the renderer
    /// wants, exactly like the panel's `Panel::theme` (see that function's
    /// doc comment for the ThemeFn plumbing) — `to_iced_theme` maps the shell
    /// ground's `surface.base` onto iced's `background`, which is what makes
    /// the *default* clear-to-background pass already paint the ground (see
    /// `Lockscreen::view` below for why we still paint it explicitly rather
    /// than depending on that).
    fn theme(&self) -> iced::Theme {
        to_iced_theme(&self.theme, Chrome::Shell)
    }

    /// `Message::UnLock` never actually reaches this function in practice —
    /// see the unlock-edge rule in this file's module doc comment: iced
    /// sessionlock's own runtime intercepts that literal variant earlier in
    /// the pipeline and asks the compositor to unlock. The arm below exists
    /// only because the match has to be exhaustive over every variant
    /// `#[to_session_message]` generates.
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::UnLock => Task::none(),

            // THE unlock edge for nested-compositor testing, and nothing
            // else (Architecture's unlock-edge rule, PLAN.md). Gated end to
            // end: this arm is the only place in the whole crate, under
            // this feature only, that ever produces a literal
            // `Message::UnLock` — which is what the arm above intercepts,
            // per this function's doc comment, before `update` would ever
            // run again with it. Never in `default-features`; never enable
            // for a release build.
            #[cfg(feature = "dev-unlock")]
            Message::DevUnlockEscapePressed => Task::done(Message::UnLock),

            // The clock module carries no state (see `modules::clock`'s doc
            // comment) — `Tick` exists only to wake the runtime so `view`
            // re-reads `Local::now()` on its next render. Nothing to store,
            // so nothing to do here, exactly like the panel's own
            // `Message::Clock` delegation.
            Message::Clock(modules::clock::Message::Tick) => Task::none(),

            // The reveal flow (Stage 4). All of the decision-making happens
            // inside `modules::reveal`; this arm only turns the `Effect` it
            // returns into the corresponding `iced::Task`.
            //
            // `Instant::now()` is read here, not inside the state machine,
            // so the machine's 30 s idle timeout stays testable with
            // injected time (see that module's doc comment).
            Message::Reveal(message) => match self.update_reveal(message) {
                Effect::None => Task::none(),

                // The password field lives on every output's surface and
                // they share one widget id, so this focuses "the password
                // field", wherever the compositor is sending keys — see
                // `modules::reveal::password_input_id`.
                Effect::Focus => {
                    iced::widget::operation::focus(modules::reveal::password_input_id())
                }

                // The PAM conversation, off the UI thread. The future
                // itself was built by the `Authenticator` and already
                // arranges its own blocking-thread dispatch (see
                // `auth::PamAuthenticator::authenticate`); all that happens
                // here is handing it to iced's executor and routing its
                // `Outcome` back into the state machine as a message.
                // The `attempt` id is minted by the state machine and only
                // copied here — it is how the machine tells this attempt's
                // answer from one it has abandoned (see
                // `modules::reveal::AttemptId`, and the M-3 section of that
                // module's doc comment). `AttemptId` is `Copy`, so the
                // `move` closure below carries it into the future's
                // completion without borrowing anything.
                Effect::Authenticate { attempt, future } => Task::perform(future, move |outcome| {
                    Message::Reveal(modules::reveal::Message::Finished { attempt, outcome })
                }),

                // ==================================================
                //  THE unlock edge. PAM said yes.
                //
                //  This is the *only* place outside the `dev-unlock`
                //  arm above where this crate constructs a literal
                //  `Message::UnLock` — the value `iced_sessionlock`'s
                //  runtime intercepts and turns into a real
                //  ext-session-lock-v1 unlock request (see this file's
                //  Stage 2 doc section). Nothing else in the crate may
                //  produce `Effect::Unlock`; see `modules::reveal`'s
                //  doc comment and its
                //  `unlock_is_produced_by_exactly_one_state_message_and_attempt`
                //  test, which asserts that as an executable claim —
                //  including, since M-3, that an abandoned attempt's late
                //  `Outcome::Authenticated` never reaches this arm.
                // ==================================================
                Effect::Unlock => Task::done(Message::UnLock),
            },

            // The temperature line (Stage 5). All of the decision-making
            // (whether to fetch at all, what to store) happens inside
            // `modules::temperature`; this arm only turns the `Effect` it
            // returns into the corresponding `iced::Task`, via the same
            // helper `Lockscreen::boot` used for the very first fetch.
            Message::Temperature(message) => temperature_task(self.temperature.update(message)),

            // Stage 7 (H-1): the decode `wallpaper::load_task` ran off the
            // UI thread has resolved — `None` here means "nothing
            // configured" or "failed to decode", and per the ink-fallback
            // contract (`wallpaper.rs`'s doc comment) that is not
            // distinguished from "hasn't loaded yet"; both just draw ink.
            Message::WallpaperLoaded(handle) => {
                // Arm the warm-up burst only when there is actually a
                // texture to upload — a `None` (nothing configured / failed
                // decode) stays ink forever, so extra frames would be pure
                // waste. See the `WALLPAPER_WARMUP_FRAMES` doc comment.
                self.wallpaper_warmup = if handle.is_some() {
                    WALLPAPER_WARMUP_FRAMES
                } else {
                    0
                };
                self.wallpaper = handle;
                Task::none()
            }

            // A warm-up tick. Like the clock's `Tick`, the message carries
            // nothing and *arriving* is its whole job — the dispatch it
            // causes is what renders a frame and lets the async GPU upload's
            // result reach the screen. All this arm does is count the burst
            // down so `always_on_subscriptions` disarms the timer.
            Message::WallpaperWarmed => {
                self.wallpaper_warmup = self.wallpaper_warmup.saturating_sub(1);
                Task::none()
            }

            // The event loop runs, so the lock request has been made: from
            // here on `always_on_subscriptions` includes the theme watcher.
            Message::Started => {
                self.follows_theme = true;
                Task::none()
            }

            // A frame of the wake fade. Like any message, it makes the runtime
            // build `view` again, which is where the fade's progress is read.
            // All that is left to do is to stop the timer once the fade is over.
            Message::WakeFrame => {
                if wake::progress(&self.theme, self.wake_started, Instant::now()) >= 1.0 {
                    self.wake_started = None;
                }
                Task::none()
            }

            // A theme event gets the stored theme and nothing else. It cannot
            // reach the reveal state, the typed password or a running PAM
            // attempt, because `follow_theme` is never handed them, and it
            // has no way to ask for an unlock, because it returns nothing.
            // Keep it that way: do not make it a method on `self`.
            Message::Appearance(event) => {
                follow_theme(&mut self.theme, event);
                Task::none()
            }
        }
    }

    /// Hand `message` to the state machine, and start the wake fade when that
    /// woke the surface (or forget it when the surface went back to rest).
    ///
    /// The fade only watches the state: the effect is returned as it came.
    fn update_reveal(&mut self, message: modules::reveal::Message) -> Effect {
        let was_awake = self.reveal.is_awake();
        let now = Instant::now();
        let effect = self.reveal.update(message, now);
        if !self.reveal.is_awake() {
            self.wake_started = None;
        } else if !was_awake && self.theme.motion.wake.duration > 0 {
            // A duration of 0 (reduced motion) has nothing to animate.
            self.wake_started = Some(now);
        }
        effect
    }

    /// Called once per output (see this file's module doc comment on why
    /// `sessionlockev` guarantees that without any surface bookkeeping
    /// here). See this file's module doc comment's "Stage 3" section for
    /// the full layering story; in short: ink base, optional cover-fit
    /// wallpaper, the §2 scrim for the current state, then the centred
    /// clock/date on top, `Fill`/`Fill` at every layer so each covers the
    /// whole output regardless of that output's resolution or scale.
    ///
    /// Teaching note (kept from Stage 2, still true): the ground layer
    /// ("ink" below and in older comments: the shell ground of the theme) is
    /// painted explicitly rather than leaning on the fact that
    /// `Lockscreen::theme`'s background already happens to be that color (iced
    /// clears every surface to the theme's background color before drawing
    /// — see `iced_core::theme::default`). That equivalence is real today
    /// but is an implementation detail of how `iced::Theme` derives its
    /// base style, not a contract this crate should depend on — and now
    /// it's also load-bearing rather than just defensive: the ink layer is
    /// the wallpaper's actual fallback (see the module doc comment's point
    /// 1), not a decorative background that happens to match.
    fn view(&self, _window: iced::window::Id) -> Element<'_, Message> {
        let ground = container(Space::new().width(Fill).height(Fill))
            .width(Fill)
            .height(Fill)
            .style(style::container::surface(&self.theme, Chrome::Shell));

        // The centred stack: clock/date always, then (Stage 5) the
        // temperature line when there is one to show, then the reveal
        // flow's avatar → name → password below both once the prompt is up.
        let mut content = column![self.clock.view(&self.theme).map(Message::Clock)]
            .align_x(Center)
            // No token names "the gap between the clock and the prompt";
            // `popover_padding` (§6's "20–22px padding") is the closest
            // content-spacing token the design system defines. See
            // `modules::reveal`'s doc comment on the size-token gaps.
            .spacing(self.theme.sizes.popover_padding);

        if let Some(temperature) = self.temperature.view(&self.theme) {
            content = content.push(temperature.map(Message::Temperature));
        }

        if self.reveal.is_awake() {
            // The wake fade (`modules::wake`): the prompt's colors carry the
            // opacity, and a wrapper around it the scale. The wrapper stays
            // when the fade ends, so the widget tree keeps its shape and the
            // password field its focus and cursor.
            let progress = wake::progress(&self.theme, self.wake_started, Instant::now());
            let faded;
            let theme = if progress < 1.0 {
                faded = wake::faded(&self.theme, progress);
                &faded
            } else {
                &*self.theme
            };
            let prompt = self.reveal.view(theme, progress).map(Message::Reveal);
            content = content.push(wake::scaled(prompt, wake::scale(&self.theme, progress)));
        }

        let centred = container(content)
            .width(Fill)
            .height(Fill)
            .center_x(Fill)
            .center_y(Fill);

        let mut layers = stack![ground];
        if let Some(wallpaper) = &self.wallpaper {
            layers = layers.push(
                image(wallpaper.clone())
                    .width(Fill)
                    .height(Fill)
                    .content_fit(ContentFit::Cover),
            );
        }
        // The style guide's "Scrims over the wallpaper" table gives the lock
        // surface *two* entries, and the surface is always in one of them —
        // so there is always a scrim, only its kind changes:
        //
        // - At rest: `ScrimKind::LockRest`, the one gradient scrim in the
        //   system. It keeps the clock legible over a bright wallpaper
        //   without hiding the image, which is why "clock, date, temperature
        //   centred, nothing else" is about *content*, not about leaving the
        //   wallpaper untreated.
        // - Awake (prompt shown): the flat `ScrimKind::LockAwake`.
        //
        // Either way it sits above the wallpaper and below the content, so
        // the clock and the prompt both read against a treated image rather
        // than against whatever the wallpaper happens to be. The tint and
        // alphas are the selected theme's; this crate does not change them.
        let scrim = if self.reveal.is_awake() {
            style::container::ScrimKind::LockAwake
        } else {
            style::container::ScrimKind::LockRest
        };
        layers = layers.push(
            container(Space::new().width(Fill).height(Fill))
                .width(Fill)
                .height(Fill)
                .style(style::container::scrim(&self.theme, Chrome::Shell, scrim)),
        );

        layers.push(centred).into()
    }

    /// The clock's minute-aligned tick (`modules::clock::Clock::
    /// subscription`) is needed unconditionally — a lock surface always
    /// shows the time, dev build or not — so it lives above the
    /// `dev-unlock` split rather than duplicated inside both halves; only
    /// the Escape listener itself is feature-gated, batched in alongside
    /// the clock's subscription under `dev-unlock` and alone without it.
    #[cfg(feature = "dev-unlock")]
    fn subscription(&self) -> iced::Subscription<Message> {
        let escape = iced::event::listen_with(|event, _status, _window| match event {
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            }) => Some(Message::DevUnlockEscapePressed),
            _ => None,
        });
        iced::Subscription::batch([self.always_on_subscriptions(), escape])
    }

    #[cfg(not(feature = "dev-unlock"))]
    fn subscription(&self) -> iced::Subscription<Message> {
        self.always_on_subscriptions()
    }

    /// Everything a lock surface subscribes to in *both* feature
    /// configurations, factored out so the `dev-unlock` split above stays a
    /// one-line difference (the Escape listener) rather than two copies of a
    /// growing batch that could drift apart.
    ///
    /// Seven things:
    ///
    /// 1. The clock's minute-aligned tick — a lock surface always shows the
    ///    time.
    /// 2. The reveal flow's idle-timeout tick, which is
    ///    `Subscription::none()` unless the prompt is actually up (see
    ///    `modules::reveal::Reveal::subscription`), so an at-rest surface
    ///    still wakes only once a minute.
    /// 3. The wake listener: any click, tap or keypress, on any output, in
    ///    any state. `_status` is deliberately ignored — iced's `text_input`
    ///    *captures* Escape without publishing a message of its own, so a
    ///    listener that skipped captured events would never see the Escape
    ///    that dismisses the prompt.
    /// 4. (Stage 5) The temperature module's own 15-minute refresh tick,
    ///    which is `Subscription::none()` when unconfigured (see
    ///    `modules::temperature::Temperature::subscription`) — an
    ///    unconfigured surface never arms a timer for a fetch it will never
    ///    make.
    /// 5. The wallpaper's post-load warm-up burst — `Subscription::none()`
    ///    except for the ~1 s right after `Message::WallpaperLoaded`
    ///    delivers a handle (see the `WALLPAPER_WARMUP_FRAMES` doc
    ///    comment), so, like the reveal and temperature timers, it costs an
    ///    at-rest surface nothing in the steady state.
    /// 6. The theme watcher, from [`Message::Started`] on. It sleeps until a
    ///    theme file or the desktop's setting changes.
    /// 7. The wake fade's frames — `Subscription::none()` except while
    ///    `wake_started` is set, that is for `motion.wake.duration` after the
    ///    surface wakes.
    fn always_on_subscriptions(&self) -> iced::Subscription<Message> {
        let input = iced::event::listen_with(|event, _status, _window| {
            modules::reveal::event_to_message(&event)
        });
        let warmup = if self.wallpaper_warmup > 0 {
            iced::time::every(WALLPAPER_WARMUP_INTERVAL).map(|_instant| Message::WallpaperWarmed)
        } else {
            iced::Subscription::none()
        };
        let wake_frames = if self.wake_started.is_some() {
            iced::time::every(wake::FRAME).map(|_instant| Message::WakeFrame)
        } else {
            iced::Subscription::none()
        };
        // The default options: with mode `auto` the desktop portal decides
        // between light and dark. The wait for it is on the watcher's own
        // thread.
        let appearance = if self.follows_theme {
            midgard::live::subscription().map(Message::Appearance)
        } else {
            iced::Subscription::none()
        };
        iced::Subscription::batch([
            self.clock.subscription().map(Message::Clock),
            self.reveal.subscription().map(Message::Reveal),
            self.temperature.subscription().map(Message::Temperature),
            input.map(Message::Reveal),
            warmup,
            appearance,
            wake_frames,
        ])
    }
}

/// The theme to draw with, from the Midgard config directory (`config_dir`,
/// or the one `$MIDGARD_CONFIG_DIR` / `~/.config/midgard` names).
///
/// Never fails: a missing or broken selection or theme file gives the built-in
/// default theme, so a theme problem cannot stop the app from locking.
///
/// `portal: false` because `boot` runs *before* the session is locked (see
/// the H-1 note in this file's module doc comment), and asking the desktop
/// portal for the color scheme can wait up to 250 ms. So with mode `auto`,
/// the theme's own default mode is used until the first event of the theme
/// watcher, about a second later at most.
fn load_theme(config_dir: Option<PathBuf>) -> Arc<Theme> {
    midgard::live::initial_with(&WatchOptions {
        config_dir,
        portal: false,
    })
}

/// Apply one event from `midgard::live` to the stored theme.
///
/// `Changed` replaces it. The first event usually repeats the theme the app
/// already has, which is harmless. There is one theme for all outputs, and
/// every `view` reads it afresh, so the swap is the whole restyle.
///
/// `Rejected` (a broken or unknown selection) keeps the theme and writes the
/// error to stderr.
///
/// This is a free function over `&mut Arc<Theme>`, with no return value, on
/// purpose: see the `Message::Appearance` arm in [`Lockscreen::update`].
fn follow_theme(current: &mut Arc<Theme>, event: AppearanceEvent) {
    match event {
        AppearanceEvent::Changed(theme) => *current = theme,
        AppearanceEvent::Rejected { error, .. } => {
            // Not `eprintln!`, which panics when stderr is a closed pipe. A
            // panic here would take the password prompt away while the
            // session stays locked.
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "gleipnir: the selected theme cannot be used ({error}) — keeping the current theme"
            );
        }
    }
}

/// Turns a `modules::temperature::Effect` into the `iced::Task` `update`
/// needs, shared by `Lockscreen::boot` (the very first fetch) and
/// `Lockscreen::update`'s `Message::Temperature` arm (every fetch after) —
/// one translation site, exactly like the reveal flow's `Effect::Authenticate`
/// arm has exactly one `Task::perform` call site. This is a free function
/// rather than a method because `Lockscreen::boot` needs it *before* a
/// `Lockscreen` value exists to call a method on.
fn temperature_task(effect: modules::temperature::Effect) -> Task<Message> {
    match effect {
        modules::temperature::Effect::None => Task::none(),
        modules::temperature::Effect::Fetch(future) => Task::perform(future, |celsius| {
            Message::Temperature(modules::temperature::Message::Fetched(celsius))
        }),
    }
}

/// The lockscreen's message enum. `#[to_session_message]` (see
/// `iced_sessionlock`'s docs) appends a `Message::UnLock` variant and the
/// `TryInto<UnLockAction>` impl the runtime needs — see this file's module
/// doc comment for exactly what that buys and does not buy.
///
/// Since Stage 4 a default build has exactly one route to `UnLock`: the
/// `Message::Reveal` arm's `Effect::Unlock` translation in `update` (see
/// this file's Stage 4 doc section). `Message::Clock` still cannot produce
/// one, and `Message::Reveal` can only do so by way of
/// `modules::reveal`'s single `PAM ok` arm. `Message::WallpaperLoaded`
/// (Stage 7) cannot either — it only ever carries image data. Nor can
/// `Message::Appearance`: its arm changes the stored theme and returns
/// `Task::none()`.
///
/// `Debug` is **hand-written** below rather than derived, for two stacked
/// reasons: iced's own tracing formats messages (a derive all the way down
/// would put the user's password in the journal one keystroke at a time —
/// the same reasoning `modules::reveal::Message` and `auth::Password` give
/// for their own redacting impls), and, since Stage 7,
/// `iced_core::image::Handle` (carried by `WallpaperLoaded`) derives
/// `Clone`/`PartialEq`/`Eq` but **not** `Debug`
/// (`iced_core-0.14.0/src/image.rs`) — so a blanket `#[derive(Debug)]` on
/// this enum would no longer even compile once that variant existed.
#[to_session_message]
#[derive(Clone)]
enum Message {
    /// Escape was pressed, anywhere on any output. See
    /// `Lockscreen::subscription` and the `update` arm above.
    #[cfg(feature = "dev-unlock")]
    DevUnlockEscapePressed,
    /// A tick from `modules::clock::Clock::subscription`, nested per the
    /// per-module-message-enum pattern (see that module's doc comment).
    Clock(modules::clock::Message),
    /// The reveal flow (Stage 4): input, the idle-timeout tick, and PAM
    /// outcomes. Nested the same way as `Clock`.
    Reveal(modules::reveal::Message),
    /// The temperature line (Stage 5): the 15-minute refresh tick and fetch
    /// outcomes. Nested the same way as `Clock`/`Reveal`.
    Temperature(modules::temperature::Message),
    /// Stage 7 (H-1): `wallpaper::load_task`'s future resolved, off the UI
    /// thread. `None` means "nothing configured" or "failed to decode" —
    /// see `Lockscreen::update`'s arm for this variant.
    WallpaperLoaded(Option<image::Handle>),
    /// A post-load warm-up tick (see `WALLPAPER_WARMUP_FRAMES`). Carries
    /// nothing, exactly like the clock's `Tick` — arriving is its whole
    /// job.
    WallpaperWarmed,
    /// A frame of the wake fade is due (see `modules::wake`).
    WakeFrame,
    /// Sent once, by `boot`. Its arrival means that the lock request has been
    /// made: see [`Lockscreen::follows_theme`].
    Started,
    /// The selected theme, its mode or the reduced-motion setting changed, or
    /// the new selection was refused. See [`follow_theme`].
    Appearance(AppearanceEvent),
}

/// Hand-written — see this enum's doc comment for why a blanket derive no
/// longer compiles once `WallpaperLoaded` carries an `image::Handle`.
/// `WallpaperLoaded` itself only ever prints whether a handle arrived, never
/// pixel data (there'd be nothing sensitive in it if it did — this is a
/// compile-time necessity, not a redaction, unlike `Password`'s).
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(feature = "dev-unlock")]
            Message::DevUnlockEscapePressed => f.write_str("DevUnlockEscapePressed"),
            Message::Clock(message) => write!(f, "Clock({message:?})"),
            Message::Reveal(message) => write!(f, "Reveal({message:?})"),
            Message::Temperature(message) => write!(f, "Temperature({message:?})"),
            Message::WallpaperLoaded(handle) => write!(
                f,
                "WallpaperLoaded({})",
                if handle.is_some() { "Some(..)" } else { "None" }
            ),
            Message::WallpaperWarmed => f.write_str("WallpaperWarmed"),
            Message::WakeFrame => f.write_str("WakeFrame"),
            Message::Started => f.write_str("Started"),
            // The name only: a whole `Theme` is hundreds of values.
            Message::Appearance(AppearanceEvent::Changed(theme)) => {
                write!(f, "Appearance(Changed({} {:?}))", theme.id, theme.mode)
            }
            Message::Appearance(AppearanceEvent::Rejected { error, .. }) => {
                write!(f, "Appearance(Rejected({error}))")
            }
            Message::UnLock => f.write_str("UnLock"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::{executor::block_on, StreamExt};
    use midgard::theme::{Mode, ResolveOptions, ThemeError, ThemeFile, INDEX_TOML};
    use modules::reveal;
    use std::sync::Mutex;
    use std::time::Duration;

    /// A scratch Midgard config directory, removed on drop. Tests never read
    /// or write the real `~/.config/midgard`.
    struct ConfigDir(PathBuf);

    impl ConfigDir {
        /// The directory is not created: see [`ConfigDir::select`].
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gleipnir-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            ConfigDir(dir)
        }

        /// Create the directory with this `theme.toml`.
        fn select(&self, theme_toml: &str) {
            std::fs::create_dir_all(&self.0).expect("create the scratch config dir");
            std::fs::write(self.0.join("theme.toml"), theme_toml).expect("write theme.toml");
        }

        fn load(&self) -> Arc<Theme> {
            load_theme(Some(self.0.clone()))
        }
    }

    impl Drop for ConfigDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_selected_theme_and_mode_are_loaded() {
        let dir = ConfigDir::new("selected");
        dir.select("theme = \"classic\"\nmode = \"dark\"\n");
        let theme = dir.load();
        assert_eq!((theme.id.as_str(), theme.mode), ("classic", Mode::Dark));
    }

    #[test]
    fn a_broken_selection_file_still_gives_the_default_theme() {
        let dir = ConfigDir::new("broken-selection");
        dir.select("theme = [not toml");
        assert_eq!(dir.load().id, "index");
    }

    #[test]
    fn a_broken_theme_file_still_gives_the_default_theme() {
        let dir = ConfigDir::new("broken-theme");
        dir.select("theme = \"mine\"\n");
        let themes = dir.0.join("themes");
        std::fs::create_dir_all(&themes).expect("create the themes dir");
        std::fs::write(themes.join("mine.toml"), "schema = [").expect("write mine.toml");
        assert_eq!(dir.load().id, "index");
    }

    #[test]
    fn a_missing_config_dir_still_gives_a_theme() {
        let dir = ConfigDir::new("missing");
        // Only "it returns a usable theme" is this crate's to assert: with no
        // file of its own the loader reads the system-wide selection, which
        // differs between machines.
        assert!(!dir.load().id.is_empty());
    }

    // ---- Following the theme while locked --------------------------------
    //
    // These drive `Lockscreen::update`, the function iced calls, and look only
    // at what comes out of it: the tasks, and the passwords that reach the
    // authenticator.

    /// Accepts every password and records it, so a test can see what the
    /// prompt still held when it was submitted.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    impl Recorder {
        fn passwords(&self) -> Vec<String> {
            self.0.lock().expect("the recorder lock").clone()
        }
    }

    impl auth::Authenticator for Recorder {
        fn authenticate(&self, password: auth::Password) -> auth::AuthFuture {
            self.0
                .lock()
                .expect("the recorder lock")
                .push(password.displayable().to_string());
            Box::pin(async { auth::Outcome::Authenticated })
        }
    }

    /// A lock surface at rest, as `boot` builds it, without reading any
    /// configuration.
    fn lockscreen() -> (Lockscreen, Arc<Recorder>) {
        let recorder = Arc::new(Recorder::default());
        let account = auth::Account {
            username: "test".into(),
            display_name: "Test User".into(),
        };
        let avatar = reveal::Avatar::Initials("TU".into());
        let app = Lockscreen {
            theme: Arc::new(Theme::index(Mode::Light)),
            follows_theme: false,
            wallpaper: None,
            wallpaper_warmup: 0,
            clock: modules::clock::Clock,
            reveal: Reveal::new(account, avatar, recorder.clone(), Instant::now()),
            wake_started: None,
            temperature: Temperature::new(None),
        };
        (app, recorder)
    }

    /// Run a task to its end and return the messages it sends to the app.
    fn messages(task: Task<Message>) -> Vec<Message> {
        let Some(actions) = iced_runtime::task::into_stream(task) else {
            return Vec::new();
        };
        block_on(actions.collect::<Vec<_>>())
            .into_iter()
            .filter_map(|action| match action {
                iced_runtime::Action::Output(message) => Some(message),
                _ => None,
            })
            .collect()
    }

    fn send(app: &mut Lockscreen, message: reveal::Message) -> Task<Message> {
        app.update(Message::Reveal(message))
    }

    fn type_password(app: &mut Lockscreen, value: &str) {
        let _ = send(
            app,
            reveal::Message::Changed(auth::Password::new(value.into())),
        );
    }

    /// Every kind of theme event: the four combinations, reduced motion, a
    /// repeat of the theme already in use, and a refusal.
    fn theme_events() -> Vec<AppearanceEvent> {
        let index = ThemeFile::from_toml_str(INDEX_TOML).expect("the built-in theme");
        let reduced = ResolveOptions {
            mode: Mode::Dark,
            reduce_motion: true,
        };
        let reduced = Theme::resolve(&index, reduced).expect("the built-in theme");
        let mut events: Vec<_> = [
            Theme::index(Mode::Light),
            Theme::index(Mode::Dark),
            Theme::classic(Mode::Light),
            Theme::classic(Mode::Dark),
            Theme::classic(Mode::Dark),
            reduced,
        ]
        .into_iter()
        .map(|theme| AppearanceEvent::Changed(Arc::new(theme)))
        .collect();
        events.push(refusal());
        events
    }

    fn refusal() -> AppearanceEvent {
        AppearanceEvent::Rejected {
            error: Arc::new(ThemeError::ThemeNotFound { id: "nope".into() }),
            // Not the theme the app has, so a test sees it if it is taken.
            kept: Arc::new(Theme::classic(Mode::Light)),
        }
    }

    /// Send every theme event, and check that none asks the runtime for
    /// anything at all: no message (so no unlock), no focus change.
    fn send_theme_events(app: &mut Lockscreen) {
        for event in theme_events() {
            let task = app.update(Message::Appearance(event));
            assert!(iced_runtime::task::into_stream(task).is_none());
        }
    }

    #[test]
    fn a_changed_theme_replaces_the_current_one() {
        let (mut app, _) = lockscreen();
        for event in theme_events() {
            let AppearanceEvent::Changed(theme) = &event else {
                continue;
            };
            let theme = theme.clone();
            let _ = app.update(Message::Appearance(event));
            assert!(Arc::ptr_eq(&app.theme, &theme));
            assert_eq!(
                app.theme().palette(),
                to_iced_theme(&theme, Chrome::Shell).palette()
            );
        }
    }

    #[test]
    fn a_rejected_theme_keeps_the_current_one() {
        let (mut app, _) = lockscreen();
        let current = Arc::new(Theme::classic(Mode::Dark));
        let _ = app.update(Message::Appearance(AppearanceEvent::Changed(
            current.clone(),
        )));
        let _ = app.update(Message::Appearance(refusal()));
        assert!(Arc::ptr_eq(&app.theme, &current));
    }

    #[test]
    fn a_theme_event_at_rest_leaves_the_surface_at_rest() {
        let (mut app, recorder) = lockscreen();
        send_theme_events(&mut app);
        assert!(!app.reveal.is_awake());

        // Still `Idle`, where input other than a wake does nothing.
        type_password(&mut app, "hunter2");
        let _ = send(&mut app, reveal::Message::Submitted);
        assert!(!app.reveal.is_awake());
        assert!(recorder.passwords().is_empty());
    }

    #[test]
    fn a_theme_event_keeps_the_prompt_and_the_typed_password() {
        let (mut app, recorder) = lockscreen();
        let _ = send(&mut app, reveal::Message::Woke);
        type_password(&mut app, "hunter2");

        send_theme_events(&mut app);
        assert!(app.reveal.is_awake());
        assert!(recorder.passwords().is_empty());

        let _ = send(&mut app, reveal::Message::Submitted);
        assert_eq!(recorder.passwords(), ["hunter2"]);
    }

    #[test]
    fn a_theme_event_does_not_disturb_a_running_attempt() {
        let (mut app, recorder) = lockscreen();
        let _ = send(&mut app, reveal::Message::Woke);
        type_password(&mut app, "hunter2");
        let attempt = send(&mut app, reveal::Message::Submitted);

        send_theme_events(&mut app);
        assert!(app.reveal.is_awake());
        // Still `Authenticating`: a second attempt is refused.
        type_password(&mut app, "again");
        let _ = send(&mut app, reveal::Message::Submitted);
        assert_eq!(recorder.passwords(), ["hunter2"]);

        // The attempt was not abandoned: its answer, and only that, unlocks.
        let answers = messages(attempt);
        let [answer @ Message::Reveal(reveal::Message::Finished { .. })] = &answers[..] else {
            panic!("expected one answer, got {answers:?}");
        };
        let unlock = messages(app.update(answer.clone()));
        assert!(matches!(unlock[..], [Message::UnLock]), "{unlock:?}");
    }

    /// A `config.toml` that cannot be used changes nothing about the lock: the
    /// app starts on the default settings, stays locked, and unlocks on a
    /// correct password.
    #[test]
    fn a_broken_config_file_does_not_touch_locking_or_unlocking() {
        let broken = [
            "[lockscreen\n",
            "lockscreen = 5\n",
            "[lockscreen]\nwallpaper = 42\nlatitude = nan\n",
            "\u{0}\u{1}not toml",
        ];
        for (number, contents) in broken.into_iter().enumerate() {
            let dir = ConfigDir::new(&format!("broken-config-{number}"));
            std::fs::create_dir_all(&dir.0).expect("create the scratch config dir");
            std::fs::write(dir.0.join("config.toml"), contents).expect("write config.toml");
            let file = midgard_config::Config::in_dir(&dir.0);
            let settings = file.load::<config::LockscreenConfig>("lockscreen");
            assert!(settings.error.is_some(), "{contents:?}");

            let recorder = Arc::new(Recorder::default());
            let account = auth::Account {
                username: "test".into(),
                display_name: "Test User".into(),
            };
            let (mut app, started) =
                Lockscreen::with_settings(settings.settings, account, recorder.clone());
            for message in messages(started) {
                assert!(!matches!(message, Message::UnLock), "{contents:?}");
                let _ = app.update(message);
            }
            assert!(app.follows_theme);
            assert!(!app.reveal.is_awake());

            let _ = send(&mut app, reveal::Message::Woke);
            type_password(&mut app, "hunter2");
            let attempt = send(&mut app, reveal::Message::Submitted);
            assert_eq!(recorder.passwords(), ["hunter2"]);
            let [answer] = &messages(attempt)[..] else {
                panic!("expected one answer for {contents:?}");
            };
            let unlock = messages(app.update(answer.clone()));
            assert!(matches!(unlock[..], [Message::UnLock]), "{unlock:?}");
        }
    }

    #[test]
    fn the_theme_is_followed_only_once_the_app_has_started() {
        let (mut app, _) = lockscreen();
        let subscriptions = |app: &Lockscreen| {
            iced::advanced::subscription::into_recipes(app.always_on_subscriptions()).len()
        };
        let before = subscriptions(&app);
        assert!(messages(app.update(Message::Started)).is_empty());
        assert_eq!(subscriptions(&app), before + 1);
    }

    // ---- The wake fade ----------------------------------------------------

    fn subscription_count(app: &Lockscreen) -> usize {
        iced::advanced::subscription::into_recipes(app.always_on_subscriptions()).len()
    }

    // `view` and `WakeFrame` read the real clock, and a test cannot say how
    // long its own steps take. So a test moves the fade's start to put it where
    // it wants it, and never counts on a step finishing within the duration.

    /// Keep the running fade at its beginning, however slow the machine is: its
    /// start is moved far ahead of the clock.
    fn hold_wake(app: &mut Lockscreen) {
        assert!(app.wake_started.is_some(), "no running fade");
        app.wake_started = Instant::now().checked_add(Duration::from_secs(3600));
    }

    /// Move the running fade's start a whole duration into the past.
    fn end_wake(app: &mut Lockscreen) {
        assert!(app.wake_started.is_some(), "no running fade");
        let duration = Duration::from_millis(app.theme.motion.wake.duration.into());
        app.wake_started = Instant::now().checked_sub(duration);
    }

    fn progress_of(app: &Lockscreen) -> f32 {
        wake::progress(&app.theme, app.wake_started, Instant::now())
    }

    #[test]
    fn waking_starts_the_fade_and_its_frames_stop_when_it_ends() {
        let (mut app, _) = lockscreen();
        let at_rest = subscription_count(&app);

        let before = Instant::now();
        let _ = send(&mut app, reveal::Message::Woke);
        let started = app.wake_started.expect("a running fade");
        assert!(before <= started && started <= Instant::now());
        hold_wake(&mut app);
        // The reveal flow's idle tick, and the fade's frames.
        assert_eq!(subscription_count(&app), at_rest + 2);

        // A frame during the fade leaves it running.
        assert!(messages(app.update(Message::WakeFrame)).is_empty());
        assert!(app.wake_started.is_some());

        end_wake(&mut app);
        let _ = app.update(Message::WakeFrame);
        assert_eq!(app.wake_started, None);
        assert_eq!(subscription_count(&app), at_rest + 1);
    }

    #[test]
    fn only_waking_starts_the_fade() {
        let (mut app, _) = lockscreen();
        let _ = send(&mut app, reveal::Message::Woke);
        end_wake(&mut app);
        let _ = app.update(Message::WakeFrame);

        // Further input, and a refused attempt, leave the prompt as it is.
        let _ = send(&mut app, reveal::Message::Woke);
        type_password(&mut app, "hunter2");
        let _ = send(&mut app, reveal::Message::Submitted);
        let _ = send(&mut app, reveal::Message::Woke);
        assert_eq!(app.wake_started, None);
    }

    #[test]
    fn going_back_to_rest_ends_the_fade_and_the_next_wake_fades_again() {
        let (mut app, _) = lockscreen();
        let at_rest = subscription_count(&app);
        let _ = send(&mut app, reveal::Message::Woke);
        let _ = send(&mut app, reveal::Message::Dismissed);
        assert_eq!(app.wake_started, None);
        assert_eq!(subscription_count(&app), at_rest);

        let _ = send(&mut app, reveal::Message::Woke);
        hold_wake(&mut app);
        assert_eq!(progress_of(&app), 0.0);
    }

    fn reduced_motion() -> Arc<Theme> {
        let index = ThemeFile::from_toml_str(INDEX_TOML).expect("the built-in theme");
        let options = ResolveOptions {
            mode: Mode::Dark,
            reduce_motion: true,
        };
        Arc::new(Theme::resolve(&index, options).expect("the built-in theme"))
    }

    #[test]
    fn under_reduced_motion_the_wake_is_instant() {
        let (mut app, _) = lockscreen();
        app.theme = reduced_motion();
        let at_rest = subscription_count(&app);
        let _ = send(&mut app, reveal::Message::Woke);
        assert_eq!(app.wake_started, None);
        assert_eq!(progress_of(&app), 1.0);
        // The idle tick only: no frames.
        assert_eq!(subscription_count(&app), at_rest + 1);
    }

    #[test]
    fn a_theme_change_neither_restarts_nor_hangs_the_fade() {
        let (mut app, _) = lockscreen();
        let _ = send(&mut app, reveal::Message::Woke);
        hold_wake(&mut app);
        let started = app.wake_started;
        send_theme_events(&mut app);
        assert_eq!(app.wake_started, started);

        // Reduced motion switched on mid-fade ends it at once.
        let _ = app.update(Message::Appearance(AppearanceEvent::Changed(
            reduced_motion(),
        )));
        assert_eq!(progress_of(&app), 1.0);
        let _ = app.update(Message::WakeFrame);
        assert_eq!(app.wake_started, None);

        // A finished fade stays finished, whatever the theme becomes.
        send_theme_events(&mut app);
        assert_eq!(progress_of(&app), 1.0);
    }

    /// No frame ever arrives: whatever next rebuilds the view gets the whole
    /// prompt.
    #[test]
    fn a_fade_that_gets_no_frame_still_ends() {
        let (mut app, _) = lockscreen();
        let _ = send(&mut app, reveal::Message::Woke);
        end_wake(&mut app);
        assert_eq!(progress_of(&app), 1.0);
    }

    // ---- Typing into the drawn prompt during the fade ---------------------
    //
    // The app's real `view`, laid out by a software renderer and fed key
    // events, with iced's widget tree carried from frame to frame as the
    // runtime does. Losing the field's focus or cursor shows as lost or
    // misplaced characters.

    use iced::advanced::renderer::Headless;
    use iced::keyboard;
    use iced_runtime::user_interface::{Cache, UserInterface};

    struct Screen {
        renderer: iced::Renderer,
        cache: Cache,
    }

    impl Screen {
        const SIZE: iced::Size = iced::Size::new(800.0, 600.0);

        fn new() -> Self {
            let renderer = block_on(<iced::Renderer as Headless>::new(
                iced::Font::DEFAULT,
                iced::Pixels(16.0),
                Some("tiny-skia"),
            ))
            .expect("the software renderer");
            Screen {
                renderer,
                cache: Cache::default(),
            }
        }

        /// Build the current view, run `act` on it, and keep the widget state.
        fn frame(
            &mut self,
            app: &Lockscreen,
            act: impl FnOnce(
                &mut UserInterface<'_, Message, iced::Theme, iced::Renderer>,
                &mut iced::Renderer,
            ),
        ) {
            let cache = std::mem::take(&mut self.cache);
            let view = app.view(iced::window::Id::unique());
            let mut ui = UserInterface::build(view, Self::SIZE, cache, &mut self.renderer);
            act(&mut ui, &mut self.renderer);
            self.cache = ui.into_cache();
        }

        fn focus(&mut self, app: &Lockscreen) {
            use iced::advanced::widget::operation::focusable::focus;
            self.frame(app, |ui, renderer| {
                ui.operate(renderer, &mut focus::<()>(reveal::password_input_id()));
            });
        }

        /// Press one key, and give the app what the field publishes.
        fn press(&mut self, app: &mut Lockscreen, key: keyboard::Key, text: Option<&str>) {
            let event = iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: keyboard::key::Physical::Unidentified(
                    keyboard::key::NativeCode::Unidentified,
                ),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::default(),
                text: text.map(Into::into),
                repeat: false,
            });
            let mut published = Vec::new();
            self.frame(app, |ui, renderer| {
                let _ = ui.update(
                    &[event],
                    iced::mouse::Cursor::Unavailable,
                    renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut published,
                );
            });
            for message in published {
                // The attempt's task is dropped: the recorder has the
                // password as soon as the attempt starts.
                let _ = app.update(message);
            }
        }

        fn type_char(&mut self, app: &mut Lockscreen, c: &str) {
            self.press(app, keyboard::Key::Character(c.into()), Some(c));
        }

        fn draw(&mut self, app: &Lockscreen) {
            self.frame(app, |ui, renderer| {
                ui.draw(
                    renderer,
                    &app.theme(),
                    &iced::advanced::renderer::Style::default(),
                    iced::mouse::Cursor::Unavailable,
                );
            });
        }
    }

    #[test]
    fn typing_during_and_after_the_fade_reaches_the_password() {
        let photo = reveal::Avatar::Photo(image::Handle::from_rgba(2, 2, vec![255; 16]));
        for avatar in [reveal::Avatar::Initials("TU".into()), photo] {
            let (mut app, recorder) = lockscreen();
            let account = auth::Account {
                username: "test".into(),
                display_name: "Test User".into(),
            };
            app.reveal = Reveal::new(account, avatar, recorder.clone(), Instant::now());
            // The theme with a wake that scales.
            app.theme = Arc::new(Theme::classic(Mode::Dark));
            let mut screen = Screen::new();

            let _ = send(&mut app, reveal::Message::Woke);
            hold_wake(&mut app);
            screen.focus(&app);
            screen.draw(&app);
            screen.type_char(&mut app, "a");
            screen.type_char(&mut app, "c");
            // Cursor between the two: kept only if the field's state is.
            screen.press(
                &mut app,
                keyboard::Key::Named(keyboard::key::Named::ArrowLeft),
                None,
            );
            screen.draw(&app);
            screen.type_char(&mut app, "b");

            // The fade ends between two key presses.
            end_wake(&mut app);
            let _ = app.update(Message::WakeFrame);
            assert_eq!(app.wake_started, None);
            screen.draw(&app);
            screen.type_char(&mut app, "d");
            screen.press(
                &mut app,
                keyboard::Key::Named(keyboard::key::Named::Enter),
                None,
            );
            assert_eq!(recorder.passwords(), ["abdc"]);
        }
    }

    /// Enter submits at once, while the prompt is still fading in.
    #[test]
    fn the_fade_does_not_delay_submitting_or_unlocking() {
        let (mut app, recorder) = lockscreen();
        let _ = send(&mut app, reveal::Message::Woke);
        hold_wake(&mut app);
        type_password(&mut app, "hunter2");
        let attempt = send(&mut app, reveal::Message::Submitted);
        assert_eq!(progress_of(&app), 0.0);
        assert_eq!(recorder.passwords(), ["hunter2"]);
        let [answer] = &messages(attempt)[..] else {
            panic!("expected one answer");
        };
        let unlock = messages(app.update(answer.clone()));
        assert!(matches!(unlock[..], [Message::UnLock]), "{unlock:?}");
    }
}
