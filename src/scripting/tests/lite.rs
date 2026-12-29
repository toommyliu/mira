use super::*;

pub(crate) fn hunt(player: Player) -> Vec<String> {
    let folder = Folder::new(&[("hunt.ts", include_str!("../../../examples/hunt.ts"))]);
    let done = start(&folder, "hunt.ts", Limits::default(), player).finish();
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.logs);
    done.logs
}
