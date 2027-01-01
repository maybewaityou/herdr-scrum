//! Cards that glide to the column that their item has moved to, and the light that moves over the
//! progress bars of those that somebody is at work on.
//!
//! Only the picture takes time. The items, the selection and what the mouse can hit are at their
//! new places at once, and a card that glides follows its place there. Where it is follows from
//! the time of the frame, not from the number of frames, so that a slow computer draws fewer of
//! them in the same time.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::LazyLock;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use ratatui::layout::Rect;

use super::view::{BoardColumn, BoardView, SprintView};

/// For how long a card glides.
const GLIDE: SignedDuration = SignedDuration::from_millis(450);
/// From one frame to the next, which makes 40 of them in a second.
const FRAME: SignedDuration = SignedDuration::from_millis(25);
/// From one frame of the light on the progress bars to the next, which makes 10 in a second.
const LIGHT_FRAME: SignedDuration = SignedDuration::from_millis(100);
/// In how many frames it crosses a bar, which takes two seconds.
const LIGHT_FRAMES: i128 = 20;
/// For how long a card is highlighted where it has come to rest.
const HIGHLIGHT: SignedDuration = SignedDuration::from_secs(1);
/// With more cards on their way, nobody could follow them.
const MOST_AT_ONCE: usize = 3;

/// The divisor of the times above in this build. Tests of a debug build make the animations
/// faster with [`TEST_DIVISOR`], so that a test that waits for a light or a glide does not wait
/// seconds; a release build ignores the setting.
const TEST_DIVISOR: &str = "HERDR_SCRUM_TEST_ANIMATION_DIVISOR";

fn scaled(usual: SignedDuration) -> SignedDuration {
    static DIVISOR: LazyLock<i64> = LazyLock::new(|| {
        let value = std::env::var(TEST_DIVISOR).ok();
        divisor_of(value.as_deref(), cfg!(debug_assertions))
    });
    SignedDuration::from_nanos((usual.as_nanos() / i128::from(*DIVISOR)) as i64)
}

fn divisor_of(value: Option<&str>, in_tests: bool) -> i64 {
    let div = value.filter(|_| in_tests);
    let div = div.and_then(|it| it.parse::<i64>().ok());
    div.filter(|div| *div > 1).unwrap_or(1)
}

#[cfg(test)]
fn scaled_of(usual: SignedDuration, value: Option<&str>, in_tests: bool) -> SignedDuration {
    let div = i128::from(divisor_of(value, in_tests));
    SignedDuration::from_nanos((usual.as_nanos() / div) as i64)
}

/// The number of the frame that shows the light at `now`. It only depends on the clock, so that
/// all bars are at the same one.
fn light_frame(now: Timestamp) -> i128 {
    now.as_nanosecond()
        .div_euclid(scaled(LIGHT_FRAME).as_nanos())
}

/// How far the light on the progress bars has come on its way at `now`, from 0 to 1.
pub fn light_phase(now: Timestamp) -> f64 {
    light_frame(now).rem_euclid(LIGHT_FRAMES) as f64 / LIGHT_FRAMES as f64
}

/// Where the card of an item belongs in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardPlace {
    pub column: BoardColumn,
    /// The row of its first line, or where that would be at the edge of the column behind which
    /// the card is out of sight. `None` if the column is not on the screen.
    pub y: Option<u16>,
    /// At least its first line is on the screen.
    pub in_sight: bool,
}

/// What a frame shows of the board, as far as cards can glide through it.
#[derive(Debug)]
pub struct ShownCards {
    pub screen: Rect,
    /// The columns on the screen, with the areas inside their frames.
    pub columns: Vec<(BoardColumn, Rect)>,
    /// The places of all cards that the filter lets through, per item id, also of those in
    /// columns that are not on the screen.
    pub places: HashMap<i64, CardPlace>,
}

/// A card on its way in a frame, without a border. It can be partly beside the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gliding {
    pub item_id: i64,
    pub x: i32,
    pub y: i32,
    pub width: u16,
}

/// What the human has chosen to see. Another card in the same place is no movement then.
#[derive(Debug, PartialEq)]
struct Scene {
    screen: Rect,
    sprint_view: SprintView,
    sprint: Option<i64>,
    filter: String,
    columns: Vec<BoardColumn>,
}

/// The place of a card without its border, in terminal cells. It is between two of them while
/// the card glides.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    x: f64,
    y: f64,
    width: f64,
}

#[derive(Debug, Clone, Copy)]
struct Glide {
    item_id: i64,
    from: Spot,
    started: Timestamp,
}

impl Glide {
    /// Where the card is on its way to `to`. `None` if it is there by now.
    fn spot(&self, to: Spot, now: Timestamp) -> Option<Spot> {
        let glide = scaled(GLIDE);
        let passed = now.duration_since(self.started);
        // The clock may have been set back.
        if passed >= glide || passed.is_negative() {
            return None;
        }
        let time = passed.as_secs_f64() / glide.as_secs_f64();
        let way = time * time * (3.0 - 2.0 * time);
        let between = |from: f64, to: f64| from + (to - from) * way;
        let from = self.from;
        let height = ((to.x - from.x).abs() / 14.0 + 1.0).min(5.0);
        Some(Spot {
            x: between(from.x, to.x),
            y: between(from.y, to.y) - (PI * way).sin() * height,
            width: between(from.width, to.width),
        })
    }
}

/// What moves on the board: the cards that glide or have just come to rest, and the light on
/// the progress bars.
#[derive(Debug, Default)]
pub struct Motion {
    /// What the last frame showed. `None` if the next one has nothing to be compared with.
    last: Option<(Scene, ShownCards)>,
    glides: Vec<Glide>,
    /// Until when a card is highlighted, per item id.
    landed: HashMap<i64, Timestamp>,
    /// Whether the light moves over a progress bar that the last frame showed.
    has_light: bool,
}

impl Motion {
    /// Have all cards at their places from now on.
    fn stop(&mut self) {
        self.glides.clear();
        self.landed.clear();
    }

    /// Whether the light needs frames of its own. While a card glides, that has enough of them.
    fn light_has_frames(&self) -> bool {
        self.has_light && self.glides.is_empty()
    }

    /// Whether a frame at `now` differs from the one at `before`.
    pub(super) fn goes_on(&self, before: Timestamp, now: Timestamp) -> bool {
        let frame_len = scaled(FRAME);
        let glide_len = scaled(GLIDE);
        let frame = |glide: &Glide, at: Timestamp| {
            let passed = at.duration_since(glide.started).min(glide_len);
            passed.as_millis().div_euclid(frame_len.as_millis())
        };
        let mut glides = self.glides.iter();
        let mut landed = self.landed.values();
        glides.any(|glide| frame(glide, before) != frame(glide, now))
            || landed.any(|until| (before < *until) != (now < *until))
            || self.light_has_frames() && light_frame(before) != light_frame(now)
    }

    /// How long it takes from `now` to the next frame that differs. `None` if nothing moves.
    fn next_frame(&self, now: Timestamp) -> Option<Duration> {
        let frame_len = scaled(FRAME);
        let light_len = scaled(LIGHT_FRAME);
        let glides = self.glides.iter().map(|glide| {
            let passed = now.duration_since(glide.started).as_micros();
            let frame = frame_len.as_micros();
            SignedDuration::from_micros((frame - passed.rem_euclid(frame)) as i64)
        });
        let landed = self.landed.values().map(|until| until.duration_since(now));
        let light = self.light_has_frames().then(|| {
            let passed = now.as_nanosecond().rem_euclid(light_len.as_nanos());
            light_len - SignedDuration::from_nanos(passed as i64)
        });
        let next = glides.chain(landed).chain(light).min()?;
        Some(Duration::try_from(next).unwrap_or_default())
    }

    /// Take over what the frame at `now` shows, and return the cards that glide in it.
    fn follow(&mut self, scene: Scene, shown: ShownCards, now: Timestamp) -> Vec<Gliding> {
        let last = self.last.take().filter(|(before, _)| *before == scene);
        let Some((_, before)) = last else {
            self.stop();
            self.last = Some((scene, shown));
            return Vec::new();
        };
        self.glides
            .retain(|glide| shown.places.contains_key(&glide.item_id));
        for (item_id, place) in moved(&before, &shown) {
            let was = before.places[&item_id];
            let glide = self.glides.iter().position(|it| it.item_id == item_id);
            // One that moves again goes on from where it is.
            let on_its_way = glide.and_then(|at| {
                let glide = self.glides[at];
                glide.spot(before.end(&scene, was, glide.from), now)
            });
            self.landed.remove(&item_id);
            let from = on_its_way.or_else(|| shown.start(&scene, was, place));
            let Some(from) = from else {
                self.glides.retain(|it| it.item_id != item_id);
                continue;
            };
            let next = Glide {
                item_id,
                from,
                started: now,
            };
            match glide {
                Some(at) => self.glides[at] = next,
                None if self.glides.len() < MOST_AT_ONCE => self.glides.push(next),
                None => {
                    self.landed.insert(item_id, now + scaled(HIGHLIGHT));
                }
            }
        }

        let mut gliding = Vec::new();
        self.glides.retain(|glide| {
            let to = shown.end(&scene, shown.places[&glide.item_id], glide.from);
            let Some(spot) = glide.spot(to, now) else {
                let until = glide.started + scaled(GLIDE) + scaled(HIGHLIGHT);
                self.landed.insert(glide.item_id, until);
                return false;
            };
            gliding.push(Gliding {
                item_id: glide.item_id,
                x: spot.x.round() as i32,
                y: spot.y.round() as i32,
                width: spot.width.round() as u16,
            });
            true
        });
        let highlight = scaled(HIGHLIGHT);
        self.landed.retain(|item_id, until| {
            let left = until.duration_since(now);
            let is_there = shown.places.contains_key(item_id);
            is_there && left.is_positive() && left <= highlight
        });
        self.last = Some((scene, shown));
        gliding
    }
}

/// The items that are in another column than `before`, and where they are now: from the left to
/// the right and from the top to the bottom.
fn moved(before: &ShownCards, shown: &ShownCards) -> Vec<(i64, CardPlace)> {
    let has_moved = |(item_id, place): &(&i64, &CardPlace)| {
        let was = before.places.get(item_id);
        was.is_some_and(|was| was.column != place.column)
    };
    let moved = shown.places.iter().filter(has_moved);
    let mut moved: Vec<_> = moved.map(|(item_id, place)| (*item_id, *place)).collect();
    moved.sort_by_key(|(item_id, place)| {
        let mut columns = shown.columns.iter();
        let column = columns.position(|(column, _)| *column == place.column);
        // What nobody sees must not take the place of what they could.
        (!place.in_sight, column, place.y, *item_id)
    });
    moved
}

impl ShownCards {
    /// The area inside the frame of a column, if that is on the screen.
    fn area(&self, column: BoardColumn) -> Option<Rect> {
        let mut columns = self.columns.iter();
        let shown = columns.find(|(shown, _)| *shown == column);
        shown.map(|(_, area)| *area)
    }

    /// The place of a card whose column is on the screen.
    fn spot(&self, column: BoardColumn, y: u16) -> Option<Spot> {
        let area = self.area(column)?;
        // The column may have become lower since the card was there.
        let last = area.bottom().saturating_sub(1).max(area.y);
        Some(Spot {
            x: f64::from(area.x),
            y: f64::from(y.clamp(area.y, last)),
            width: f64::from(area.width),
        })
    }

    /// The place beside the screen for a card in a column that is not on it, as high and as wide
    /// as at `other`, the other end of its way.
    fn beside(&self, scene: &Scene, column: BoardColumn, other: Spot) -> Spot {
        let place = |column: &BoardColumn| {
            let mut columns = scene.columns.iter();
            let place = columns.position(|it| it == column);
            // Those that the board does not have come where it would have them by itself.
            (place, column.standard_place())
        };
        let hidden = place(&column);
        let is_left = self.columns.first().is_some_and(|(first, _)| {
            let first = place(first);
            match (hidden.0, first.0) {
                (Some(hidden), Some(first)) => hidden < first,
                _ => hidden.1 < first.1,
            }
        });
        // One cell more, for the border.
        let x = if is_left {
            f64::from(self.screen.x) - other.width - 1.0
        } else {
            f64::from(self.screen.right()) + 1.0
        };
        Spot { x, ..other }
    }

    /// Where the card that was at `was` sets out to `place`: from the column that it leaves, as
    /// that is on the screen now. `None` if nobody can see either end of its way.
    fn start(&self, scene: &Scene, was: CardPlace, place: CardPlace) -> Option<Spot> {
        match self.spot(was.column, was.y.or(place.y)?) {
            Some(from) => (was.in_sight || place.in_sight).then_some(from),
            None => {
                let to = self.spot(place.column, place.y?)?;
                let from = self.beside(scene, was.column, to);
                place.in_sight.then_some(from)
            }
        }
    }

    /// Where the way of a card ends that set out at `from`.
    fn end(&self, scene: &Scene, place: CardPlace, from: Spot) -> Spot {
        let to = place.y.and_then(|y| self.spot(place.column, y));
        to.unwrap_or_else(|| self.beside(scene, place.column, from))
    }
}

impl BoardView {
    /// Tell what the frame shows, and get the cards that glide in it. Drawing calls this, because
    /// nothing else knows how high the cards are. A card has moved if it is in another column
    /// than in the last frame, whoever moved the item.
    pub fn follow_cards(&self, shown: ShownCards) -> Vec<Gliding> {
        let mut motion = self.motion.borrow_mut();
        let scene = Scene {
            screen: shown.screen,
            sprint_view: self.sprint_view,
            sprint: self.viewed_sprint().map(|sprint| sprint.id),
            filter: self.filter.clone(),
            columns: self.columns(),
        };
        // What moves behind an overlay has moved when the human is back. What they move there
        // glides as soon as it is closed.
        if self.active_modal().is_some() {
            motion.stop();
            motion.last = Some((scene, shown));
            return Vec::new();
        }
        motion.follow(scene, shown, self.now)
    }

    /// Whether the card of this item has just come to rest in another column.
    pub fn has_landed(&self, item_id: i64) -> bool {
        self.motion.borrow().landed.contains_key(&item_id)
    }

    /// Have the next frame show all cards at their places, wherever they were in the last one.
    /// Call this when something else was on the screen in between.
    pub fn forget_motion(&self) {
        self.motion.take();
    }

    /// How long the board can wait at most before it has to be drawn again because of a card
    /// that glides or is highlighted, or of the light on a progress bar. `None` if there is none.
    pub fn next_frame(&self, now: Timestamp) -> Option<Duration> {
        self.motion.borrow().next_frame(now)
    }

    /// Tell whether the light moves over a progress bar that the frame shows. Drawing calls this,
    /// because nothing else knows which cards are on the screen.
    pub fn follow_light(&self, is_shown: bool) {
        self.motion.borrow_mut().has_light = is_shown;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_debug_build_speeds_the_animations_of_tests() {
        assert_eq!(
            scaled_of(GLIDE, Some("10"), true),
            SignedDuration::from_millis(45)
        );
        assert_eq!(
            scaled_of(HIGHLIGHT, Some("10"), true),
            SignedDuration::from_millis(100)
        );
        assert_eq!(scaled_of(GLIDE, Some("10"), false), GLIDE);
        assert_eq!(scaled_of(LIGHT_FRAME, None, true), LIGHT_FRAME);
        assert_eq!(divisor_of(Some("1"), true), 1);
        assert_eq!(divisor_of(Some("soon"), true), 1);
        assert_eq!(GLIDE, SignedDuration::from_millis(450));
        assert_eq!(FRAME, SignedDuration::from_millis(25));
        assert_eq!(LIGHT_FRAME, SignedDuration::from_millis(100));
        assert_eq!(HIGHLIGHT, SignedDuration::from_secs(1));
    }
}
