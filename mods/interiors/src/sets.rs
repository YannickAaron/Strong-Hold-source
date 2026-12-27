//! The buildings with a room: the game's sprites they are made of and what goes away when they open.

/// `size` x `size` tiles, sprites `<sheet> <first>` onwards; `tall` px from the footprint's front corner to the top.
pub struct Set {
    pub name: &'static str,
    pub sheet: &'static str,
    pub first: i32,
    pub size: i32,
    pub tall: f32,
    /// How far up the front walls the opening goes, px.
    pub opening: f32,
    /// `Wall`: only the front opens, roof and soldiers stay. `Roof(h)`: the building's sprites taller than h px fade out.
    pub opens: Opens,
    /// Game objects on the building (sprite name prefixes) that would hang in the open room.
    pub hides: &'static [&'static str],
    /// The room turns with the map: pictures `_t1`..`_t3` for the other quarter turns.
    pub turns: bool,
}

#[derive(PartialEq)]
pub enum Opens { Wall, Roof(f32) }

/// A keep's door: tiles in front of it that hide the opening.
pub const DOOR: std::ops::RangeInclusive<i32> = 1314..=1328;

const GATE: &[&str] = &["anim_castle 011", "anim_castle 012", "anim_castle 013", "anim_castle 014", "anim_castle 044", "anim_castle 045", "body_gate-"];

const fn castle(name: &'static str, first: i32, size: i32, tall: f32, opening: f32, hides: &'static [&'static str], turns: bool) -> Set {
    Set { name, sheet: "tile_castle", first, size, tall, opening, opens: Opens::Wall, hides, turns }
}
const fn house(name: &'static str, sheet: &'static str, first: i32, size: i32, tall: f32, flat: f32) -> Set {
    Set { name, sheet, first, size, tall, opening: tall, opens: Opens::Roof(flat), hides: &["anim_"], turns: false }
}
const B: &str = "tile_buildings2";
const C: &str = "tile_churches";

pub static SETS: [Set; 32] = [
    castle("square_tower", 136, 6, 612.0, 333.0, &[], false),
    castle("round_tower", 244, 6, 624.0, 333.0, &[], false),
    castle("defence_turret", 61, 5, 549.0, 318.0, &[], false),
    castle("perimeter_turret", 13, 4, 476.0, 288.0, &[], false),
    castle("stone_keep", 714, 7, 425.0, 180.0, &[], true),
    castle("arab_keep", 518, 7, 391.0, 170.0, &[], false),
    castle("arab_keep_b", 567, 7, 391.0, 170.0, &[], false),
    castle("great_keep", 1072, 11, 792.0, 368.0, &["anim_castle 027", "anim_castle 134"], true),
    castle("small_gate", 395, 5, 407.0, 222.0, GATE, false),
    castle("small_gate_b", 370, 5, 407.0, 222.0, GATE, false),
    castle("large_gate", 469, 7, 524.0, 268.0, GATE, false),
    castle("large_gate_b", 420, 7, 523.0, 268.0, GATE, false),
    house("barracks", B, 326, 5, 321.0, 80.0),
    house("engineers", B, 605, 5, 281.0, 80.0),
    house("tunnellers", B, 630, 5, 297.0, 80.0),
    house("house_weaver", B, 797, 4, 293.0, 80.0),
    house("house_scribe", B, 813, 4, 275.0, 80.0),
    house("house_potter", B, 1192, 4, 266.0, 80.0),
    house("house_poor", B, 1208, 4, 240.0, 80.0),
    house("house_farm", B, 1224, 4, 261.0, 80.0),
    house("house_herbs", B, 765, 4, 221.0, 80.0),
    house("house_joiner", B, 781, 4, 228.0, 80.0),
    house("chapel", C, 251, 6, 425.0, 80.0),
    house("small_mosque", C, 287, 6, 432.0, 80.0),
    house("church", C, 170, 9, 481.0, 80.0),
    house("mosque", C, 661, 9, 602.0, 80.0),
    house("cathedral", C, 1, 13, 787.0, 80.0),
    house("grand_mosque", C, 492, 13, 1084.0, 80.0),
    house("arab_outpost", B, 1265, 5, 219.0, 40.0),
    house("bedouin_outpost", B, 1315, 5, 199.0, 40.0),
    house("bedouin_stockade", B, 1240, 5, 295.0, 40.0),
    house("mercenary_post", B, 253, 5, 196.0, 40.0),
];

/// The number of sprite `name` in `sheet`: "tile_castle 136" -> 136.
pub fn number(name: &str, sheet: &str) -> Option<i32> { name.strip_prefix(sheet)?.strip_prefix(' ')?.parse().ok() }

/// Sprite k of an n x n building: how many tiles it lies behind the front corner to the right and to the left. The
/// sprites count in rows across the screen, from the front corner back.
pub fn cell(k: i32, n: i32) -> Option<(i32, i32)> {
    let mut k = k;
    if k < 0 { return None; }
    for j in 0..2 * n - 1 {
        let first = (j - n + 1).max(0);
        let count = j.min(n - 1) - first + 1;
        if k < count { return Some((first + k, j - first - k)); }
        k -= count;
    }
    None
}

#[test]
fn cells_cover_the_footprint() {
    assert_eq!([0, 1, 2, 3, 8, 9, -1].map(|k| cell(k, 3)), [Some((0, 0)), Some((0, 1)), Some((1, 0)), Some((0, 2)), Some((2, 2)), None, None]);
    for n in [4, 13] {
        let mut all: Vec<_> = (0..n * n).map(|k| cell(k, n).unwrap()).collect();
        all.sort();
        assert_eq!(all, (0..n).flat_map(|x| (0..n).map(move |y| (x, y))).collect::<Vec<_>>());
    }
    assert_eq!((number("tile_castle 136", "tile_castle"), number("tile_castle_x 1", "tile_castle"), number("tile_castle", "tile_castle")), (Some(136), None, None));
}
