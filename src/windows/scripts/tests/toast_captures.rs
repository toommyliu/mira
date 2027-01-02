use super::*;
use crate::windows::toast_captures::{Raise, shoot};

#[test]
fn snapshot_toast_captures() {
    for (context, width, height) in [
        ("scripts", WIDTH, HEIGHT),
        ("scripts-min", MIN_WIDTH, MIN_HEIGHT),
    ] {
        let temp = crate::test_support::scratch(context);
        crate::test_support::write(
            &temp.join("scripts/hunt.ts"),
            include_str!("../../../../examples/hunt.ts"),
        );
        shoot(
            context,
            gpui::size(px(width), px(height)),
            |raised, window, cx| {
                init_stores(&temp, cx);
                cx.new(|cx| {
                    let client = snapshot_client(&temp, Some("Alt 1"), window, cx);
                    let scripts = scripts_for_client(client, &temp, window, cx);
                    scripts.package_dialogs.update(cx, |dialogs, cx| {
                        for raise in raised {
                            let Raise::Install(install) = raise else {
                                panic!("Scripts never raises {raise:?}");
                            };
                            dialogs.raise(install, cx);
                        }
                    });
                    scripts
                })
            },
        );
        std::fs::remove_dir_all(temp).unwrap();
    }
}
