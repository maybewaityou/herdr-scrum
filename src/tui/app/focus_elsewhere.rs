//! `f` on an item whose agent is on another Machine. That one is asked to show the agent, and the
//! board goes on meanwhile.

use super::{App, WorkerUpdate};
use crate::service::focus::Nowhere;
use crate::service::focus_elsewhere::{NotShown, ShownElsewhere, wait};
use crate::store::Store;
use crate::tui::ui::{StatusText, status_text};

impl App {
    /// Ask the Machine that the agent of the item `key` is on, as `nowhere` says. What becomes of
    /// that shows once it has answered.
    pub(super) fn focus_elsewhere(&mut self, key: &str, nowhere: Nowhere) {
        if let Some(asking) = self.asking.get(key) {
            // It has an answer within the minute, and would only move the focus twice.
            self.view.info(StatusText::from(&asking.message()));
            return;
        }
        let asking = match self.ask_to_focus(nowhere) {
            Ok(asking) => asking,
            Err(error) => return self.view.error(not_shown(&error)),
        };
        self.view.info(StatusText::from(&asking.message()));
        self.asking.insert(key.to_string(), asking.clone());

        // A copy has no part in this. A database in memory is that of a test.
        let Some(database) = self.local().path().map(ToOwned::to_owned) else {
            return;
        };
        let (tx, config, key) = (self.start_tx.clone(), self.config.clone(), key.to_string());
        std::thread::spawn(move || {
            let store = Store::open(&database).map_err(anyhow::Error::from);
            let result = store.and_then(|mut store| wait(&mut store, &config, &asking));
            let _ = tx.send(WorkerUpdate::FocusedElsewhere { key, result });
        });
    }

    pub(super) fn finish_focus_elsewhere(
        &mut self,
        key: &str,
        result: anyhow::Result<ShownElsewhere>,
    ) {
        self.asking.remove(key);
        match result {
            Ok(shown) => self.report(StatusText::from(&shown.message()), false),
            Err(error) => self.report(not_shown(&error), true),
        }
    }
}

fn not_shown(error: &anyhow::Error) -> StatusText {
    match error.downcast_ref::<NotShown>() {
        Some(why) => StatusText::from(&why.message()),
        None => status_text!("focus: {}", format_args!("{error:#}")),
    }
}
