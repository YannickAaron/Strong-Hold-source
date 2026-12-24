//! A short, local epilogue. Orders here are poses on the final draw list; neither
//! the clock nor any of the movement is part of the match or its replay.
use crate::{replay::{self, World}, Cam};
use std::collections::BTreeMap;

const CHARGE: f32 = 2.8;
const BETWEEN: f32 = 2.2;
const STRIKE: f32 = 0.45;

#[derive(Debug, PartialEq)]
enum Action {
    Fall,
    Rush { group: usize, rank: usize },
    Lord { hit: f32, facing: i16, keep: Option<(i16, i16)> },
}

#[derive(Debug, PartialEq)]
pub struct Battle {
    actions: BTreeMap<i32, Action>,
    targets: Vec<i32>,
    groups: usize,
    focus: i32,
}

pub struct Pose {
    pub base: [f32; 2],
    pub row: i32,
    pub image: i16,
    pub alpha: f32,
}

impl Battle {
    #[cfg(feature = "live")]
    pub fn capture(m: &shc_sim::mem::Mem, end: &crate::endgame::End, keeper: i32) -> Option<Self> {
        use shc_sim::{buildings, scenario::military, units::{self, u, OBJ}};
        if end.winners.is_empty() { return None; }
        let (mut defenders, mut lords, mut army) = (vec![], vec![], vec![]);
        for id in 1..m.i32(OBJ).clamp(0, 10_000) {
            let r = u(id);
            let (ty, owner) = (m.i16(r + 0x8e) as i32, m.i16(r + 0x96) as i32);
            if !(1..=8).contains(&owner) || owner == keeper || m.i16(r + 0x8c) != 2 || m.i16(r + 0x2a0) != 0 { continue; }
            if end.winners.iter().any(|&(p, _)| p as i32 == owner) {
                if crate::koth::fighter(ty) { army.push(id); }
            } else if ty == 55 {
                let (x, y) = (m.i16(r + 0xc4) as i32, m.i16(r + 0xc6) as i32);
                let keep = if units::valid_xy(m, x, y) {
                    let b = units::bld(m, units::tile(m, x, y)) as i32;
                    (b > 0 && (0x28..=0x2c).contains(&buildings::kind(m, b))).then(|| {
                        let r = buildings::rec(b);
                        let half = m.i32(r + 0xf8) as i16 / 2;
                        (m.i16(r + 0xee) + half, m.i16(r + 0xf0) + half)
                    })
                } else { None };
                lords.push((id, m.i16(r + 0x54) & 7, keep));
            } else if military(ty) {
                defenders.push(id);
            }
        }
        Self::plan(defenders, lords, army)
    }

    fn plan(defenders: Vec<i32>, lords: Vec<(i32, i16, Option<(i16, i16)>)>, army: Vec<i32>) -> Option<Self> {
        let focus = *defenders.first().or(army.first())?;
        let mut actions: BTreeMap<_, _> = defenders.into_iter().map(|id| (id, Action::Fall)).collect();
        let mut targets = vec![];
        // Split the attackers between keeps. If there are fewer soldiers than
        // lords, send them on to the next keep when the camera cuts.
        let groups = army.len().min(lords.len());
        for (i, (lord, facing, keep)) in lords.into_iter().filter(|_| groups > 0).enumerate() {
            targets.push(lord);
            actions.insert(lord, Action::Lord { hit: CHARGE + i as f32 * BETWEEN + STRIKE, facing, keep });
        }
        if groups > 0 {
            for (i, id) in army.into_iter().enumerate() {
                actions.insert(id, Action::Rush { group: i % groups, rank: i / groups });
            }
        }
        Some(Self { actions, targets, groups, focus })
    }

    pub fn duration(&self) -> f32 { CHARGE + self.targets.len().saturating_sub(1) as f32 * BETWEEN + 1.8 }

    fn shot(&self, t: f32) -> usize {
        // Cut to the next keep once the previous lord has fallen.
        let index = ((t - (CHARGE + STRIKE + 1.0 - BETWEEN)) / BETWEEN) as usize;
        index.min(self.targets.len().saturating_sub(1))
    }

    pub fn camera(&self, world: &World, t: f32, w: f32, h: f32) -> Option<Cam> {
        let id = if t < 0.9 { self.focus } else { self.targets.get(self.shot(t)).copied().unwrap_or(self.focus) };
        let r = world.objs.get(&(2, id))?;
        let [x, y] = replay::chimp_base(r, 0);
        let zoom = (h / 670.0 * (1.0 + 0.12 * (t / self.duration()).min(1.0))).clamp(0.55, 2.0);
        Some(Cam { zoom, off: [w * 0.66 - x * zoom, h * 0.55 - y * zoom], ..Default::default() })
    }

    pub fn pose(&self, world: &World, id: i32, r: &replay::Rec, t: f32) -> Option<Pose> {
        let action = self.actions.get(&id)?;
        let row = |r: &replay::Rec| (r[1] - r[2] + r[12] % 50) as i32;
        let mut pose = Pose { base: replay::chimp_base(r, 0), row: row(r), image: r[4], alpha: 1.0 };
        match *action {
            Action::Fall => {
                pose.alpha = (1.0 - (t - 0.38) * 2.0).clamp(0.0, 1.0);
            }
            Action::Lord { hit, facing, .. } if t >= hit => {
                // court::lord_dying: 28 eight-direction frames, then fade.
                pose.image = 0x4b9 + facing + 8 * (((t - hit) * 34.0) as i16).clamp(1, 28);
                pose.alpha = (1.0 - (t - hit - 0.85) * 2.0).clamp(0.0, 1.0);
            }
            Action::Rush { group, rank } => {
                let i = group + self.shot(t).saturating_sub(group) / self.groups * self.groups;
                let lord = self.targets[i];
                let arrival = CHARGE + i as f32 * BETWEEN + (rank % 9) as f32 * 0.045;
                let target = world.objs.get(&(2, lord))?;
                let [x, y] = replay::chimp_base(target, 0);
                let facing = |x: f32, y: f32| ((x.atan2(-y * 2.0) / std::f32::consts::FRAC_PI_4).round() as i16).rem_euclid(8);
                // Leave an opening on the near side of the ring so the lord
                // stays visible through the strike. Only the front rank lunges.
                let angle = ((rank * 5 % 9) as f32 - 4.0) * 0.53;
                let radius = 65.0 + ((rank / 9) as f32).sqrt() * 49.0;
                let (mut dx, mut dy) = (radius * angle.sin(), -radius * angle.cos() * 0.52);
                let remaining = (arrival - t).max(0.0);
                if let Some(Action::Lord { keep: Some((kx, ky)), .. }) = self.actions.get(&lord) {
                    // Enter behind the parapet. Only the vanguard comes up
                    // onto the roof; the rest disappear inside the keep.
                    let (kx, ky) = replay::to_west_pub(world.rot, *kx, *ky);
                    let [cx, cy] = replay::cell_px(kx, ky);
                    let cy = cy + y - replay::cell_px(target[1], target[2])[1];
                    if remaining > 1.35 {
                        let f = t / (arrival - 1.35);
                        let dir = facing(cx - pose.base[0], cy - pose.base[1]);
                        pose.base[0] += (cx - pose.base[0]) * f;
                        pose.base[1] += (cy - pose.base[1]) * f;
                        pose.row += ((row(target) - 6 - pose.row) as f32 * f).round() as i32;
                        pose.alpha = ((1.0 - f) * 8.0).min(1.0);
                        pose.image = 1 + dir + ((t * 26.0) as i16 % 16) * 8;
                        return Some(pose);
                    }
                    pose.alpha = if rank < 9 { ((1.35 - remaining) * 5.0).min(1.0) } else { 0.0 };
                    pose.base = [cx + (rank as f32 - 4.0) * 12.0, cy - 44.0];
                    pose.row = row(target);
                    // Keep the formation inside the isometric roof diamond.
                    let d = (x + dx - cx).abs() + 2.0 * (y + dy - cy).abs();
                    if d > 139.0 {
                        dx = cx + (x + dx - cx) * 139.0 / d - x;
                        dy = cy + (y + dy - cy) * 139.0 / d - y;
                    }
                }
                // Compress the long crossing into the first part of the shot.
                // Keep the last few tiles on screen for at least a second.
                let distance = (x - pose.base[0]).hypot(y - pose.base[1]);
                let final_leg = (440.0 / distance.max(1.0)).min(1.0);
                let travel = if remaining > 1.35 {
                    (1.0 - final_leg) * t / (arrival - 1.35)
                } else { 1.0 - final_leg * remaining / 1.35 };
                let swing = ((t - arrival) / STRIKE).clamp(0.0, 1.0) * std::f32::consts::PI;
                let reach = if rank < 9 { 1.0 - swing.sin() * 0.62 } else { 1.0 };
                let dir = if t < arrival { facing(x - pose.base[0], y - pose.base[1]) } else { facing(-dx, -dy) };
                let step = if t < arrival && travel > 0.0 { ((t * 26.0) as i16 + id as i16) % 16 } else { 0 };
                pose.image = 1 + dir + step * 8;
                pose.base[0] += (x + dx * reach - pose.base[0]) * travel;
                pose.base[1] += (y + dy * reach - pose.base[1]) * travel - swing.sin() * 6.0;
                pose.row += ((row(target) - pose.row) as f32 * travel).round() as i32;
            }
            _ => {}
        }
        Some(pose)
    }

    // Pivot at the feet. This also handles mounted units and custom sprites
    // whose sheets don't share an infantry death cycle.
    pub fn fall(&self, id: i32, t: f32, [x, y]: [f32; 2], tris: &mut [crate::Tri]) {
        if !matches!(self.actions.get(&id), Some(Action::Fall)) { return; }
        let angle = (t / 0.38).min(1.0).powi(2) * std::f32::consts::FRAC_PI_2;
        let (sin, cos) = if id % 2 == 0 { angle } else { -angle }.sin_cos();
        for (_, tri) in tris {
            for v in tri {
                let (dx, dy) = (v.pos[0] - x, v.pos[1] - y);
                v.pos = [x + dx * cos - dy * sin, y + dx * sin + dy * cos];
            }
        }
    }
}

#[test]
fn fallen_troops_and_staggered_charges_leave_the_world_untouched() {
    let b = Battle::plan(vec![1], vec![(2, 0, None), (3, 5, None)], vec![4, 5]).unwrap();
    let mut world = World::new();
    for id in 1..=5 {
        let mut r = [0; 21];
        r[1] = 300 + id as i16 * 10;
        r[2] = 350;
        r[4] = 1;
        world.objs.insert((2, id), r);
    }
    let pose = |id, t| b.pose(&world, id, &world.objs[&(2, id)], t).unwrap();
    assert_eq!(pose(1, 0.9).alpha, 0.0);
    assert!(pose(4, 2.0).base[0] > pose(4, 0.0).base[0]);
    assert_eq!(pose(2, CHARGE).image, 1);
    assert!(pose(2, CHARGE + 0.7).image > 1);
    assert_eq!(pose(3, CHARGE + 0.7).image, 1);
    assert_eq!(pose(3, b.duration()).alpha, 0.0);
    assert_eq!(world.objs[&(2, 4)][1], 340);
    let solo = Battle::plan(vec![], vec![(2, 0, None), (3, 5, None)], vec![4]).unwrap();
    assert_eq!(solo.pose(&world, 4, &world.objs[&(2, 4)], solo.duration()).unwrap().base, pose(5, b.duration()).base);
    assert_eq!(solo.pose(&world, 3, &world.objs[&(2, 3)], solo.duration()).unwrap().alpha, 0.0);
    assert!(Battle::plan(vec![], vec![(2, 0, None)], vec![]).is_none());
}
