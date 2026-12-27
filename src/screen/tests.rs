use super::geometry::Cursor;
use super::*;

fn scene() -> Scene {
    let window = serde_json::from_value(json!({
        "address":"0x1234", "monitor":7, "at":[-800,-30], "size":[800,1200],
        "mapped":true, "hidden":false, "workspace":{"id":2}, "pid":42
    }))
    .unwrap();
    let outputs = serde_json::from_value(json!([
        {"id":1,"name":"eDP-1","x":0,"y":0,"width":1920,"height":1080,
         "scale":1,"transform":0,"dpmsStatus":true},
        {"id":7,"name":"DP-1","x":-864,"y":-40,"width":1920,"height":1080,
         "scale":1.25,"transform":1,"dpmsStatus":true}
    ]))
    .unwrap();
    Scene::new(window, outputs, Cursor { x: -1, y: 1 }).unwrap()
}

fn mark() -> Highlight {
    serde_json::from_value(json!({
        "frame_id":"fresh", "monitor_id":7, "x":780,"y":1190,"width":20,"height":10
    }))
    .unwrap()
}

#[test]
fn rotated_fractional_output_and_negative_origin_map_once() {
    let mut scene = scene();
    assert_eq!(scene.output().bounds().unwrap(), [-864, -40, 864, 1536]);
    assert_eq!(scene.cursor_in_frame(), Some([799, 31]));
    assert_eq!(scene.place(&mark(), "fresh").unwrap(), [844, 1200, 20, 10]);
    scene.cursor.x = 0;
    assert_eq!(scene.cursor_in_frame(), None);
}

#[test]
fn reject_wrong_ids_and_out_of_frame_geometry_before_rendering() {
    let scene = scene();
    assert_eq!(scene.place(&mark(), "old"), Err(STALE));
    let mut wrong = mark();
    wrong.monitor_id = 1;
    assert_eq!(scene.place(&wrong, "fresh"), Err(STALE));
    let mut untrusted = mark();
    untrusted.label = "bad\nlabel".into();
    assert_eq!(scene.place(&untrusted, "fresh"), Err(INVALID));
    for (x, y, width, height) in [
        (0, 0, 0, 1),
        (781, 0, 20, 1),
        (0, 1191, 1, 10),
        (1, 1, i32::MAX, 1),
        (-1, 0, 1, 1),
    ] {
        let invalid = Highlight {
            x,
            y,
            width,
            height,
            ..mark()
        };
        assert_eq!(scene.place(&invalid, "fresh"), Err(INVALID));
    }
}

#[test]
fn invalid_scale_overlaps_and_straddling_windows_are_not_captured() {
    for edit in 0..5 {
        let Scene {
            mut window,
            mut outputs,
            cursor,
            ..
        } = scene();
        match edit {
            0 => outputs[1].scale = 0.0,
            1 => outputs[1].transform = 8,
            2 => outputs[0].x = -1,
            3 => window.size[0] += 1,
            _ => window.hidden = true,
        }
        assert!(Scene::new(window, outputs, cursor).is_err());
    }
}

#[test]
fn a_changed_window_cursor_or_output_and_expired_frames_are_stale() {
    let original = scene();
    assert_eq!(original.check(&scene(), Duration::ZERO), Ok(()));
    assert_eq!(original.check(&scene(), TTL), Err(STALE));
    for edit in 0..4 {
        let mut current = scene();
        match edit {
            0 => current.window.address = "0xabcd".into(),
            1 => current.window.at[0] -= 1,
            2 => current.cursor.y += 1,
            _ => current.outputs[1].scale = 1.0,
        }
        assert_eq!(original.check(&current, Duration::ZERO), Err(STALE));
    }
}
