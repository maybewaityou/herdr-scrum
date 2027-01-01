//! The choice of the Start Queue on this computer, for the copies of the boards that it shares.

use super::machine_choice::chosen_queue;
use crate::config::Config;
use crate::store::{Store, StoreError};

/// Have the next copy of the board say what the queue chose for each entry, as the settings of
/// this computer and its Machines see it now.
pub(super) fn show(store: &mut Store, config: &Config, board_id: i64) -> Result<(), StoreError> {
    let Some(board) = store.board_by_id(board_id)? else {
        return Ok(());
    };
    let queue = chosen_queue(store, &board, config)?;
    store.show_queue_choices(&queue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::domain::{Difficulty, ItemKind, NewItem, Status};
    use crate::service::joined_boards::open_copy;
    use crate::service::joined_boards::tests::Joining;
    use crate::service::start_queue::{QueueFor, QueuedAgent, queue_starts};

    fn hard_item(store: &mut Store, board_id: i64, title: &str) -> String {
        let item = NewItem {
            kind: ItemKind::Task,
            title: title.to_string(),
            description: None,
            acceptance: None,
            priority: 3,
            points: None,
            difficulty: Some(Difficulty::Hard),
            labels: Vec::new(),
            external_ref: None,
            workspace_id: None,
            pane_id: None,
            tab_id: None,
            agent_name: None,
            due_on: None,
            estimate_minutes: None,
            spent_minutes: None,
            goal_item: false,
            machine: None,
        };
        let item = store.create_item(board_id, &item, None).expect("item");
        store
            .move_item(board_id, &item.key, Status::Ready)
            .expect("ready");
        item.key
    }

    fn by_item(
        queue: &[(String, crate::domain::QueuedStart)],
        key: &str,
    ) -> crate::domain::QueuedStart {
        queue
            .iter()
            .find(|(queued, _)| queued == key)
            .map(|(_, queued)| queued.clone())
            .expect("in the queue")
    }

    /// The copy shows what the Main Machine showed, although it does not know its settings.
    #[test]
    fn a_copy_shows_the_queue_choice_of_the_main_machine() {
        let mut both = Joining::new();
        let hard = hard_item(&mut both.mac.store, both.demo.id, "hard");
        both.check_in();
        let mut config: Config = toml::from_str(
            "[wip_limits.machines]\nmini = 0\n[machines.mac]\nmax_difficulty = \"medium\"\n",
        )
        .expect("config");
        let agent = QueuedAgent {
            kind: "claude".to_string(),
            args: None,
        };
        queue_starts(
            &mut both.mac.store,
            &both.demo,
            &config,
            std::slice::from_ref(&hard),
            QueueFor::Usual,
            &agent,
        )
        .expect("queue");
        let on_mac = chosen_queue(&both.mac.store, &both.demo, &config).expect("queue");
        let host = by_item(&on_mac, &hard);
        assert_eq!(
            host.choice,
            Some(crate::domain::QueueChoice {
                now: None,
                waits_for: Some(crate::domain::machine_choice::Lack::Room),
                difficulty: Difficulty::Hard,
            })
        );
        both.check_in_with(&config);
        let copy = open_copy(&both.mini.store, &both.joined)
            .expect("open")
            .expect("a copy");
        // The settings here say nothing about the queue of the Main Machine.
        let there = chosen_queue(&copy.store, &copy.board, &Config::default()).expect("queue");
        let copied = by_item(&there, &hard);
        assert_eq!(copied.choice, host.choice);
        assert_eq!(copied.ahead, host.ahead);
        assert_eq!(copied.standing(), host.standing());
        assert_eq!(copied.chosen(), host.chosen());
    }
}
