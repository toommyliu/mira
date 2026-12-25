use std::collections::HashMap;

use crate::{
    accounts::{AccountId, setups::SetupId},
    ids::TabId,
};

#[derive(Debug, Default)]
pub(crate) struct Redactor {
    accounts: HashMap<AccountId, usize>,
    tabs: HashMap<TabId, usize>,
    setups: HashMap<SetupId, usize>,
}

impl Redactor {
    pub(crate) fn seeded(
        accounts: impl IntoIterator<Item = AccountId>,
        setups: impl IntoIterator<Item = SetupId>,
    ) -> Self {
        let mut redactor = Self::default();
        for account in accounts {
            redactor.account_number(&account);
        }
        for setup in setups {
            redactor.setup_number(setup);
        }
        redactor
    }

    pub(crate) fn account(&mut self, id: &AccountId) -> String {
        format!("Account {}", self.account_number(id))
    }

    pub(crate) fn tab(&mut self, tab: TabId, account: Option<&AccountId>) -> String {
        let number = match account {
            Some(account) => self.account_number(account),
            None => {
                let next = self.next_account();
                *self.tabs.entry(tab).or_insert(next)
            }
        };
        format!("Account {number}")
    }

    pub(crate) fn setup(&mut self, id: SetupId) -> String {
        format!("Setup {}", self.setup_number(id))
    }

    fn account_number(&mut self, id: &AccountId) -> usize {
        if let Some(&number) = self.accounts.get(id) {
            return number;
        }
        let number = self.next_account();
        self.accounts.insert(id.clone(), number);
        number
    }

    fn next_account(&self) -> usize {
        self.accounts.len() + self.tabs.len() + 1
    }

    fn setup_number(&mut self, id: SetupId) -> usize {
        let next = self.setups.len() + 1;
        *self.setups.entry(id).or_insert(next)
    }
}

pub(crate) fn map_name(area: &str) -> String {
    let map = match area.rsplit_once('-') {
        Some((map, room))
            if !map.is_empty() && !room.is_empty() && room.bytes().all(|b| b.is_ascii_digit()) =>
        {
            map
        }
        _ => area,
    };
    let mut letters = map.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_and_manual_tabs_share_one_sequence_that_never_renumbers() {
        let [main, alt, late] = ["Main", "alt", "late"].map(AccountId::of);
        let mut redactor = Redactor::seeded([main.clone(), alt.clone()], []);
        let (first_tab, second_tab) = (TabId::next(), TabId::next());

        assert_eq!(redactor.account(&alt), "Account 2");
        assert_eq!(redactor.tab(first_tab, None), "Account 3");
        assert_eq!(redactor.account(&late), "Account 4");
        assert_eq!(redactor.tab(second_tab, None), "Account 5");
        assert_eq!(redactor.tab(first_tab, None), "Account 3");
        assert_eq!(redactor.tab(second_tab, Some(&main)), "Account 1");
        assert_eq!(redactor.account(&AccountId::of("MAIN")), "Account 1");

        let mut reordered = Redactor::seeded([alt.clone(), main.clone()], []);
        assert_eq!(reordered.account(&alt), "Account 1");
        assert_eq!(redactor.account(&late), "Account 4");
    }

    #[test]
    fn setups_count_from_one_in_saved_order_and_keep_their_number() {
        let [first, second, added] = [1, 2, 3].map(SetupId::numbered);
        let mut redactor = Redactor::seeded([], [first, second]);
        assert_eq!(redactor.setup(second), "Setup 2");
        assert_eq!(redactor.setup(added), "Setup 3");
        assert_eq!(redactor.setup(first), "Setup 1");
        assert_eq!(redactor.account(&AccountId::of("main")), "Account 1");
    }

    #[test]
    fn map_names_drop_the_room_number_and_start_with_a_capital() {
        for (area, shown) in [
            ("battleon-12345", "Battleon"),
            ("house-98765", "House"),
            ("yulgar", "Yulgar"),
            ("Battleon", "Battleon"),
            ("doom-wood", "Doom-wood"),
            ("tercessuinotlim-1-2", "Tercessuinotlim-1"),
            ("-42", "-42"),
            ("bludrut-", "Bludrut-"),
            ("", ""),
        ] {
            assert_eq!(map_name(area), shown, "{area}");
        }
    }
}
