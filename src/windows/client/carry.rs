use std::rc::Rc;

use gpui::{Context, EntityId};
use mira_ui::primitives::Pick;

use super::Client;

impl Client {
    pub(super) fn picked_rows(&self) -> Rc<[usize]> {
        if self.picked.is_empty() {
            return Rc::default();
        }
        let rows: Rc<[usize]> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(row, session)| {
                *row == self.active || self.picked.contains(&session.view.entity_id())
            })
            .map(|(row, _)| row)
            .collect();
        if rows.len() > 1 { rows } else { Rc::default() }
    }

    pub(super) fn chosen_with(&self, tab: EntityId) -> Vec<EntityId> {
        let picked: Vec<EntityId> = self
            .picked_rows()
            .iter()
            .map(|&row| self.sessions[row].view.entity_id())
            .collect();
        if picked.contains(&tab) {
            picked
        } else {
            vec![tab]
        }
    }

    pub(super) fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if self.asking() {
            return;
        }
        let tab = |row: usize| Some(self.sessions.get(row)?.view.entity_id());
        match pick {
            Pick::Toggle(row) => {
                let Some(tab) = tab(row).filter(|_| row != self.active) else {
                    return;
                };
                if !self.picked.insert(tab) {
                    self.picked.remove(&tab);
                }
            }
            Pick::Extend(row) => {
                self.picked = (self.active.min(row)..=self.active.max(row))
                    .filter_map(tab)
                    .collect();
            }
            Pick::Clear => self.picked.clear(),
        }
        cx.notify();
    }
}
