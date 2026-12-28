use mira_protocol::{MapFile, Position};
#[path = "fixtures/map.rs"]
mod map_fixture;
use map_fixture::map_bytes;

#[test]
fn root_labels_filter_stage_pads_and_resolve_door_setters() {
    let map = MapFile::parse(&map_bytes()).unwrap();
    assert_eq!(map.cells.len(), 2);
    let cell = map.cell("Enter").unwrap();
    assert_eq!(cell.pads.len(), 1);
    assert_eq!(cell.pads[0].name, "Spawn");
    assert_eq!(cell.pads[0].position, Position { x: 160., y: 310. });
    let door = &cell.doors[0];
    assert_eq!(
        (door.id, door.cell.as_str(), door.pad.as_str()),
        (501, "Hall", "Left")
    );
    assert!(map.cell("Hall").unwrap().pads.is_empty());
    assert!(map.cell("Hall").unwrap().doors.is_empty());
    assert!(MapFile::parse(b"not a map").is_none());
    assert!(MapFile::parse(b"CWS\x0a\xff\xff\xff\xff").is_none());
}
