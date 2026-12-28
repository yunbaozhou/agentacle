use super::*;

const SCREEN: Rect = Rect {
    left: -1931,
    top: 283,
    right: 11,
    bottom: 1337,
};
const EDITOR: Composer = Composer {
    left: -1263,
    top: 1158,
    width: 966,
    running: true,
};

#[test]
fn follows_motion_on_negative_coordinates_and_scales_only_the_pet() {
    let original = EDITOR.frame(SCREEN, SCREEN, 96).unwrap();
    assert_eq!(
        (original.x, original.y, original.width, original.height),
        (-1263, 1101, 966, 60)
    );
    let moved = Rect {
        left: 0,
        right: 1942,
        top: 0,
        bottom: 1054,
    };
    let frame = EDITOR.frame(SCREEN, moved, 144).unwrap();
    assert_eq!(
        (frame.x, frame.y, frame.width, frame.height),
        (668, 789, 966, 90)
    );
    assert!(frame.running);
}

#[test]
fn detects_a_second_native_resize_after_changing_monitors() {
    let frame = EDITOR.frame(SCREEN, SCREEN, 96).unwrap();
    let actual = Rect { left: -1263, top: 1101, right: -619, bottom: 1141 };
    assert!(!frame.matches(actual));
    assert!(frame.matches(Rect { right: -297, bottom: 1161, ..actual }));
}

#[test]
fn discards_stale_or_invalid_composer_positions() {
    let resized = Rect {
        right: 10,
        ..SCREEN
    };
    assert!(EDITOR.frame(SCREEN, resized, 96).is_none());
    for editor in [
        Composer {
            width: 120,
            ..EDITOR
        },
        Composer {
            width: i32::MAX,
            ..EDITOR
        },
        Composer {
            left: -2000,
            ..EDITOR
        },
        Composer { top: 280, ..EDITOR },
        Composer {
            top: 1400,
            ..EDITOR
        },
    ] {
        assert!(editor.frame(SCREEN, SCREEN, 96).is_none());
    }
}
