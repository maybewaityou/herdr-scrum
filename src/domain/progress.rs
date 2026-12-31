//! How far an item has come, for the columns whose cards have a progress bar.
//!
//! In Progress only its agent knows that, see [`Steps`]. In Review the board sees it by itself:
//! an item gets through one [`ReviewStage`] after the other.

use serde::Serialize;

use super::{CheckRound, CheckState, Item, ItemReview, Message, ReviewState, Status, Steps};

/// What an item in Review has to get through until it is Done, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStage {
    /// The checks of the Definition of Done.
    Checks,
    /// The verdict of a Reviewer.
    Review,
    /// Somebody accepts it, and it is merged. That makes it Done, so no item in Review is
    /// through with this.
    Acceptance,
}

impl ReviewStage {
    pub fn label(self) -> &'static str {
        match self {
            ReviewStage::Checks => "checks",
            ReviewStage::Review => "review",
            ReviewStage::Acceptance => "acceptance and merge",
        }
    }
}

/// How it goes with one stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageState {
    /// Nobody has begun with it, or it has failed.
    Open,
    UnderWay,
    /// It has passed with this commit, and says nothing about another one. `None` if nobody
    /// knows which one it was, for example without Git.
    Passed(Option<String>),
}

impl StageState {
    /// Whether it has passed with what the work is at `now`, as far as that is known.
    fn holds(&self, now: Option<&str>) -> bool {
        match self {
            StageState::Open | StageState::UnderWay => false,
            StageState::Passed(commit) => match (commit, now) {
                (Some(commit), Some(now)) => commit == now,
                (None, _) | (_, None) => true,
            },
        }
    }
}

impl From<&CheckRound> for StageState {
    fn from(round: &CheckRound) -> Self {
        match round.state {
            CheckState::Pending | CheckState::Running => StageState::UnderWay,
            CheckState::Passed => StageState::Passed(round.commit.clone()),
            CheckState::Failed | CheckState::Cancelled => StageState::Open,
        }
    }
}

impl From<&ItemReview> for StageState {
    fn from(review: &ItemReview) -> Self {
        match review.state {
            ReviewState::Pending => StageState::UnderWay,
            ReviewState::Approved => StageState::Passed(review.commit.clone()),
            ReviewState::Rejected | ReviewState::Cancelled => StageState::Open,
        }
    }
}

/// How an item in Review stands with the stages that there are for it. Those in which nothing
/// has happened and nothing will are `None`. Acceptance and merge are always among them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewStages {
    pub checks: Option<StageState>,
    pub review: Option<StageState>,
    /// It waits to be merged or is being merged.
    pub is_accepted: bool,
}

impl ReviewStages {
    pub fn total(&self) -> u32 {
        1 + u32::from(self.checks.is_some()) + u32::from(self.review.is_some())
    }

    /// How many of them the item is through with, whose work is at the commit `now`. What passed
    /// with another commit does not count, but what the Finalizer commits undoes nothing.
    pub fn passed(&self, now: Option<&str>) -> u32 {
        let passed = self.before_acceptance();
        passed.filter(|(_, state)| self.holds(state, now)).count() as u32
    }

    /// The one that the item has to get through next. What somebody is at work on comes first:
    /// a board may go on to the review although the checks have failed.
    pub fn next(&self, now: Option<&str>) -> ReviewStage {
        if self.is_accepted {
            return ReviewStage::Acceptance;
        }
        let mut under_way = self.before_acceptance();
        let under_way = under_way.find(|(_, state)| **state == StageState::UnderWay);
        let mut open = self.before_acceptance();
        let open = open.find(|(_, state)| !self.holds(state, now));
        let next = under_way.or(open);
        next.map_or(ReviewStage::Acceptance, |(stage, _)| stage)
    }

    /// How far an item is with them whose work is at the commit `now`.
    pub fn at(&self, now: Option<&str>) -> ReviewProgress {
        ReviewProgress {
            done: self.passed(now),
            total: self.total(),
            next: self.next(now),
        }
    }

    fn before_acceptance(&self) -> impl Iterator<Item = (ReviewStage, &StageState)> {
        let checks = self.checks.iter().map(|it| (ReviewStage::Checks, it));
        let review = self.review.iter().map(|it| (ReviewStage::Review, it));
        checks.chain(review)
    }

    fn holds(&self, state: &StageState, now: Option<&str>) -> bool {
        state.holds(now.filter(|_| !self.is_accepted))
    }
}

/// How many stages an item in Review is through with, and which one is next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ReviewProgress {
    pub done: u32,
    pub total: u32,
    pub next: ReviewStage,
}

impl ReviewProgress {
    /// Such as `1/3 · next: review`, for the details of the item.
    pub fn standing(&self) -> Message {
        let done = format!("{}/{}", self.done, self.total);
        let next = Message::new(self.next.label(), []);
        Message::parts("{} · next: {}", vec![done.into(), next.into()])
    }
}

/// The bar on the card of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressBar {
    /// Nobody has said how far the item is, so nothing is made up.
    Unknown,
    /// This many of all steps or stages are done.
    Done { done: u32, total: u32 },
}

impl ProgressBar {
    /// `None` for an item in a column without bars. `steps` are those that its agent has
    /// reported, and `stages` are how it stands in Review, where its work is at the commit `now`.
    pub fn of(
        item: &Item,
        steps: Option<Steps>,
        stages: Option<&ReviewStages>,
        now: Option<&str>,
    ) -> Option<Self> {
        let known = match item.column() {
            _ if item.archived_at.is_some() => return None,
            Status::InProgress => steps.map(|Steps { done, total }| (done, total)),
            Status::Review => stages.map(|stages| (stages.passed(now), stages.total())),
            _ => return None,
        };
        let done = |(done, total)| ProgressBar::Done { done, total };
        Some(known.map_or(ProgressBar::Unknown, done))
    }

    /// How many of `cells` are full: at least one once anything is done, and not all of them
    /// before everything is.
    pub fn full_cells(self, cells: usize) -> usize {
        match self {
            ProgressBar::Unknown | ProgressBar::Done { done: 0, .. } => 0,
            ProgressBar::Done { done, total } if done >= total => cells,
            ProgressBar::Done { done, total } => {
                let (done, total) = (done as usize, total as usize);
                let nearest = (cells * done + total / 2) / total;
                nearest.min(cells.saturating_sub(1)).max(1)
            }
        }
    }

    /// Over how many of `cells` the light goes while somebody is at work: over what is done and
    /// the step after that, which counts as at least three cells. If nobody knows the steps, it
    /// goes over all of them.
    pub fn light_end(self, cells: usize) -> usize {
        match self {
            ProgressBar::Unknown | ProgressBar::Done { total: 0, .. } => cells,
            ProgressBar::Done { total, .. } => {
                let step = cells.div_ceil(total as usize).max(3);
                (self.full_cells(cells) + step).min(cells)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{AgentRole, AgentWait};

    use crate::domain::ItemKind;

    fn passed(commit: &str) -> Option<StageState> {
        Some(StageState::Passed(Some(commit.to_string())))
    }

    /// Such as `1/3 review` for an item whose work is at the commit `now`.
    fn shown(stages: &ReviewStages, now: Option<&str>) -> String {
        let next = stages.next(now).label();
        format!("{}/{} {next}", stages.passed(now), stages.total())
    }

    #[test]
    fn an_item_gets_through_the_stages_that_there_are_one_after_the_other() {
        let open = || Some(StageState::Open);
        let nowhere = StageState::Passed(None);
        for (checks, review, expected) in [
            (open(), open(), "0/3 checks"),
            (Some(StageState::UnderWay), open(), "0/3 checks"),
            (passed("a"), open(), "1/3 review"),
            (passed("a"), Some(StageState::UnderWay), "1/3 review"),
            (passed("a"), passed("a"), "2/3 acceptance and merge"),
            (open(), None, "0/2 checks"),
            (passed("a"), None, "1/2 acceptance and merge"),
            (None, open(), "0/2 review"),
            (None, passed("a"), "1/2 acceptance and merge"),
            (None, None, "0/1 acceptance and merge"),
            // Without Git there is no commit to compare.
            (
                Some(nowhere.clone()),
                Some(nowhere),
                "2/3 acceptance and merge",
            ),
            // A human may ask for a review first, and a board may only warn of failed checks.
            (open(), passed("a"), "1/3 checks"),
            (open(), Some(StageState::UnderWay), "0/3 review"),
        ] {
            let stages = ReviewStages {
                checks,
                review,
                is_accepted: false,
            };
            assert_eq!(shown(&stages, Some("a")), expected, "{stages:?}");
        }
    }

    #[test]
    fn the_details_and_the_json_say_how_many_are_done_and_which_one_is_next() {
        let mut stages = ReviewStages {
            checks: Some(StageState::Open),
            review: Some(StageState::Open),
            is_accepted: false,
        };
        for (done, next, label) in [
            (0, "checks", "checks"),
            (1, "review", "review"),
            (2, "acceptance", "acceptance and merge"),
        ] {
            match done {
                1 => stages.checks = passed("a"),
                2 => stages.review = passed("a"),
                _ => {}
            }
            let progress = stages.at(Some("a"));
            let expected = format!("{done}/3 · next: {label}");
            assert_eq!(progress.standing().to_string(), expected);
            let json = serde_json::to_value(progress).expect("JSON");
            let expected = serde_json::json!({ "done": done, "total": 3, "next": next });
            assert_eq!(json, expected);
        }
        let after_another = stages.at(Some("b")).standing();
        assert_eq!(after_another.to_string(), "0/3 · next: checks");
    }

    #[test]
    fn a_new_commit_undoes_what_passed_with_another_one() {
        let mut stages = ReviewStages {
            checks: passed("a"),
            review: passed("a"),
            is_accepted: false,
        };
        assert_eq!(shown(&stages, Some("b")), "0/3 checks");
        stages.checks = passed("b");
        assert_eq!(shown(&stages, Some("b")), "1/3 review");
        // Nobody knows yet where the work is, or never will.
        assert_eq!(shown(&stages, None), "2/3 acceptance and merge");
    }

    #[test]
    fn what_the_finalizer_commits_undoes_nothing() {
        let mut stages = ReviewStages {
            checks: passed("a"),
            review: passed("a"),
            is_accepted: true,
        };
        assert_eq!(shown(&stages, Some("b")), "2/3 acceptance and merge");
        // The human has accepted it without the Reviewer.
        stages.review = Some(StageState::Open);
        assert_eq!(shown(&stages, Some("b")), "1/3 acceptance and merge");
    }

    fn item(status: Status) -> Item {
        let new = serde_json::json!({
            "id": 1, "board_id": 1, "key": "S-1", "kind": ItemKind::Task, "title": "a",
            "status": status, "priority": 1, "labels": [], "created_at": "", "updated_at": "",
            "rank": 0,
        });
        serde_json::from_value(new).expect("an item")
    }

    #[test]
    fn only_items_in_progress_and_in_review_have_a_bar() {
        let steps = Steps { done: 3, total: 5 };
        let stages = ReviewStages {
            checks: passed("a"),
            ..ReviewStages::default()
        };
        for status in Status::ALL {
            let mut item = item(status);
            let bar = |item: &Item| ProgressBar::of(item, Some(steps), Some(&stages), Some("a"));
            let expected = match status {
                Status::InProgress => Some(ProgressBar::Done { done: 3, total: 5 }),
                Status::Review => Some(ProgressBar::Done { done: 1, total: 2 }),
                _ => None,
            };
            assert_eq!(bar(&item), expected, "{status}");
            let unknown = expected.map(|_| ProgressBar::Unknown);
            assert_eq!(ProgressBar::of(&item, None, None, None), unknown);
            item.archived_at = Some("2026-12-30T00:00:00Z".to_string());
            assert_eq!(bar(&item), None, "archived, {status}");
        }
        // It is in Blocked meanwhile.
        let mut waiting = item(Status::Review);
        waiting.waiting = Some(AgentWait {
            role: AgentRole::Reviewer,
            agent: None,
            since: String::new(),
            machine: None,
        });
        assert_eq!(ProgressBar::of(&waiting, None, Some(&stages), None), None);
    }

    #[test]
    fn a_bar_is_only_empty_or_full_if_nothing_or_everything_is_done() {
        let full = |done, total, cells| ProgressBar::Done { done, total }.full_cells(cells);
        assert_eq!([full(3, 5, 10), full(1, 3, 9), full(2, 3, 10)], [6, 3, 7]);
        for total in 1..=Steps::MOST {
            for cells in 2..=60 {
                assert_eq!(full(0, total, cells), 0);
                assert_eq!(full(total, total, cells), cells);
                let between: Vec<_> = (1..total).map(|done| full(done, total, cells)).collect();
                assert!(between.is_sorted(), "{total} in {cells}: {between:?}");
                let has_both = |full: &usize| (1..cells).contains(full);
                assert!(between.iter().all(has_both), "{total} in {cells}");
            }
        }
        assert_eq!(ProgressBar::Unknown.full_cells(10), 0);
    }

    #[test]
    fn the_light_goes_as_far_as_the_step_that_is_being_done() {
        let end = |done, total, cells| ProgressBar::Done { done, total }.light_end(cells);
        // 4/6 on 20 cells: 13 are full, one step is 4 cells.
        assert_eq!(end(4, 6, 20), 17);
        // 3/5 on 20 cells: 12 are full, one step is 4 cells.
        assert_eq!(end(3, 5, 20), 16);
        // Of many steps, one would be hard to see.
        assert_eq!(end(19, 100, 20), 7);
        assert_eq!(end(0, 100, 20), 3);
        // It never goes beyond the bar.
        assert_eq!(end(5, 5, 20), 20);
        assert_eq!(end(4, 6, 4), 4);
        assert_eq!(ProgressBar::Unknown.light_end(20), 20);
        for total in 1..=Steps::MOST {
            for cells in 4..=60 {
                for done in 0..total {
                    let end = end(done, total, cells);
                    let next = ProgressBar::Done {
                        done: done + 1,
                        total,
                    };
                    let next = next.full_cells(cells);
                    assert!((next..=cells).contains(&end), "{done}/{total} in {cells}");
                }
            }
        }
    }
}
