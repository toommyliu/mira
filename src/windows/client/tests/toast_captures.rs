use super::*;
use crate::{
    accounts::{AccountId, account_settings},
    data_file::block_replacement,
    windows::toast_captures::{Raise, shoot},
};

#[test]
fn snapshot_toast_captures() {
    let scratch = tempfile::tempdir().unwrap();
    let locked = std::cell::RefCell::new(Vec::new());
    shoot("client", size(px(920.), px(566.)), |raised, window, cx| {
        let dir = scratch.path().join(locked.borrow().len().to_string());
        let settings_path = dir.join("settings.json");
        let characters = dir.join("characters");
        let character_path = characters.join("alice/settings.json");
        std::fs::create_dir_all(character_path.parent().unwrap()).unwrap();
        std::fs::write(&settings_path, "{}").unwrap();
        std::fs::write(&character_path, "{}").unwrap();
        let blocked = |app: bool, accounts: bool| {
            [(app, &settings_path), (accounts, &character_path)]
                .into_iter()
                .filter(|(blocked, _)| *blocked)
                .map(|(_, path)| block_replacement(path.clone()))
                .collect::<Vec<_>>()
        };
        locked.borrow_mut().push(
            raised
                .iter()
                .flat_map(|raise| match raise {
                    Raise::Unsaved { app, accounts } => blocked(*app, *accounts),
                    _ => Vec::new(),
                })
                .collect::<Vec<_>>(),
        );
        settings::init(settings_path.clone(), cx);
        account_settings::init(characters.clone(), cx);
        for raise in raised {
            match raise {
                Raise::Unsaved { app, accounts } => {
                    if *app {
                        settings::set_confirm_close(false, cx);
                    }
                    if *accounts {
                        account_settings::change(&AccountId::of("alice"), cx, |settings| {
                            settings.options.frame_rate = Some(30)
                        });
                    }
                }
                shared => shared.publish(cx),
            }
        }
        let client = Client::empty_for_tests(&dir, cx);
        client.update(cx, |client, cx| client.watch_notices(window, cx));
        client
    });
}
