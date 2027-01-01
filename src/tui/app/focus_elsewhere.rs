//! `f` on an item whose agent is on another Machine. That one is asked to show the agent, and the
//! board goes on meanwhile.

use super::{App, WorkerUpdate};
use crate::service::focus::Nowhere;
use crate::service::focus_elsewhere::{NotShown, ShownElsewhere, wait};
use crate::store::Store;
use crate::tui::ui::status_text;

impl App {
    /// Ask the Machine that the agent of the item `key` is on, as `nowhere` says. What becomes of
    /// that shows once it has answered.
    pub(super) fn focus_elsewhere(&mut self, key: &str, nowhere: Nowhere) {
        if let Some(asking) = self.asking.get(key) {
            // It has an answer within the minute, and would only move the focus twice.
            let text = self.message(&asking.message());
            self.view.info(text);
            return;
        }
        let asking = match self.ask_to_focus(nowhere) {
            Ok(asking) => asking,
            Err(error) => {
                let text = match error.downcast_ref::<NotShown>() {
                    Some(why) => self.message(&why.message()),
                    None => status_text!("focus: {}", format_args!("{error:#}")),
                };
                return self.view.error(text);
            }
        };
        let text = self.message(&asking.message());
        self.view.info(text);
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
            Ok(shown) => {
                let text = self.message(&shown.message());
                self.report(text, false);
            }
            Err(error) => {
                let text = match error.downcast_ref::<NotShown>() {
                    Some(why) => self.message(&why.message()),
                    None => status_text!("focus: {}", format_args!("{error:#}")),
                };
                self.report(text, true);
            }
        }
    }
}
