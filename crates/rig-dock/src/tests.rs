use super::*;
use std::path::PathBuf;

const STACK_FAN_ADDED: Settings = Settings { display_as: DockDisplay::Stack, show_as: DockView::Fan, arrangement: DockSort::DateAdded };

/// A tile as the Dock stores it after a restart: extra keys rig never sets.
fn dock_written(url: &str, showas: i64) -> Value {
    let mut tile = new_tile(Path::new("/tmp/x"), &STACK_FAN_ADDED);
    if let Value::Dict(t) = &mut tile {
        t.insert("GUID".into(), Value::Int(349864200));
        if let Some(Value::Dict(d)) = t.get_mut("tile-data") {
            d.insert("book".into(), Value::Data(vec![1, 2, 3]));
            d.insert("file-mod-date".into(), Value::Int(222006439712679));
            d.insert("showas".into(), Value::Int(showas));
            d.insert(
                "file-data".into(),
                Value::Dict(BTreeMap::from([("_CFURLString".into(), Value::String(url.into())), ("_CFURLStringType".into(), Value::Int(15))])),
            );
        }
    }
    tile
}

#[test]
fn new_tiles_point_at_the_folder_with_an_encoded_url() {
    let folder = PathBuf::from("/Users/someone/Desktop/My Screenshots");
    let tile = new_tile(&folder, &STACK_FAN_ADDED);
    assert_eq!(file_url(&folder), "file:///Users/someone/Desktop/My%20Screenshots/");
    assert_eq!(tile_path(&tile).as_deref(), Some("/Users/someone/Desktop/My Screenshots"));
    assert!(differences(&tile, &STACK_FAN_ADDED).is_empty());
    let Value::Dict(t) = &tile else { panic!() };
    assert_eq!(t.get("tile-type"), Some(&Value::String("directory-tile".into())));
    let Some(Value::Dict(d)) = t.get("tile-data") else { panic!() };
    assert_eq!(d.get("file-label"), Some(&Value::String("My Screenshots".into())));
    assert_eq!(d.get("showas"), Some(&Value::Int(1)));
    assert_eq!(d.get("arrangement"), Some(&Value::Int(2)));
}

#[test]
fn finds_tiles_however_the_dock_spelled_the_path() {
    let tiles = vec![
        dock_written("file:///Users/someone/Downloads/", 1),
        dock_written("file://localhost/Users/someone/Desktop/My%20Screenshots/", 1),
        // _CFURLStringType 0: a plain path.
        dock_written("/Users/someone/Documents", 1),
    ];
    assert_eq!(find(&tiles, Path::new("/Users/someone/Downloads")), Some(0));
    assert_eq!(find(&tiles, Path::new("/Users/someone/Desktop/My Screenshots/")), Some(1));
    assert_eq!(find(&tiles, Path::new("/Users/someone/Documents")), Some(2));
    assert_eq!(find(&tiles, Path::new("/Users/someone/Desktop")), None);
    assert_eq!(find(&[Value::String("junk".into())], Path::new("/")), None);
}

#[test]
fn overlay_changes_only_the_managed_settings() {
    let tile = dock_written("file:///Users/someone/Downloads/", 3);
    let want = Settings { display_as: DockDisplay::Folder, show_as: DockView::Grid, arrangement: DockSort::Name };
    assert_eq!(differences(&tile, &want), ["displayas 0 → folder", "showas 3 → grid", "arrangement 2 → name"]);
    let updated = overlay(&tile, &want);
    assert!(differences(&updated, &want).is_empty());
    let (Value::Dict(before), Value::Dict(after)) = (&tile, &updated) else { panic!() };
    assert_eq!(after.get("GUID"), before.get("GUID"));
    let (Some(Value::Dict(b)), Some(Value::Dict(a))) = (before.get("tile-data"), after.get("tile-data")) else { panic!() };
    for k in ["book", "file-mod-date", "file-data", "file-label", "file-type"] {
        assert_eq!(a.get(k), b.get(k), "{k}");
    }
}

#[test]
fn unset_or_odd_values_have_no_tiles() {
    assert!(tiles(None).is_empty());
    assert!(tiles(Some(&Value::Int(1))).is_empty());
    assert_eq!(tiles(Some(&Value::Array(vec![Value::Int(1)]))).len(), 1);
    assert_eq!(describe(&STACK_FAN_ADDED), "stack, fan, sorted by dateAdded");
}
