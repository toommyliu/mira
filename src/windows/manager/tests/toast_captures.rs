use super::{
    snapshots::{manager_scene, opening},
    *,
};
use crate::windows::{dotnet::Notice, toast_captures::shoot};

#[test]
fn snapshot_toast_captures() {
    let dir = crate::test_support::scratch("manager-toasts");
    shoot("manager", opening(), |raised, window, cx| {
        manager_scene(
            &dir,
            Scene::MidRun,
            None,
            window,
            cx,
            |manager, window, cx| {
                for raise in raised {
                    raise.publish(cx);
                }
                manager.dotnet = Some(Notice::watch(window, cx, |manager| &mut manager.dotnet));
            },
        )
    });
    std::fs::remove_dir_all(dir).unwrap();
}
