//! v4-Step 2: pure geometry of the full taskbar surface (`TaskbarMode::FullReplace`).
//!
//! The surface is one embedded layered child of `Shell_TrayWnd` from the
//! taskbar's left edge to [`safe_surface_right`] (just before the native tray,
//! its `^` chevron included — never covered). Inside it (logical px):
//!
//! * Left island at `x = 10`: `[♫]` 38 × h idle, or the 268 × h player pill.
//! * Centre island on the monitor's centre: `[❖]` 40 × h (+ 16 × 3 accent dash
//!   while the drawer is open) · 1 × 18 divider (6 px each side) · app slots
//!   40 × h with 4 px gaps (32 px when space runs out), clamped to
//!   `[left island right + 12, surface width − 12]`.
//!
//! Everything here is pure and unit-tested; `taskbar_bar` paints and routes input.

use crate::drawer_config::TaskbarAnchor;
use crate::win32::monitor;
use crate::win32::taskbar_bar::{bar_height, hit_test, right_bound, HitZone, ACTIVE_W, BTN_W, PLAYER_X};
use windows::Win32::Foundation::RECT;

// ───────────────────────────── Polish 1: 4 edges ─────────────────────────────

/// The edge of its monitor the native taskbar sits on (Win11 26300: all four).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaskbarEdge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl TaskbarEdge {
    pub fn is_vertical(self) -> bool {
        matches!(self, TaskbarEdge::Left | TaskbarEdge::Right)
    }
    /// The drawer's `enterFrom` (slides in from the taskbar side).
    pub fn enter_from(self) -> &'static str {
        match self {
            TaskbarEdge::Bottom => "Bottom",
            TaskbarEdge::Top => "Top",
            TaskbarEdge::Left => "Left",
            TaskbarEdge::Right => "Right",
        }
    }
    pub fn to_u8(self) -> u8 {
        self as u8
    }
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => TaskbarEdge::Top,
            2 => TaskbarEdge::Left,
            3 => TaskbarEdge::Right,
            _ => TaskbarEdge::Bottom,
        }
    }
}

/// Pure: which edge of `mon` the taskbar `tray` is docked to.
pub fn detect_taskbar_edge(tray: &RECT, mon: &RECT) -> TaskbarEdge {
    if (tray.right - tray.left) >= (tray.bottom - tray.top) {
        if (tray.top - mon.top).abs() <= (mon.bottom - tray.bottom).abs() {
            TaskbarEdge::Top
        } else {
            TaskbarEdge::Bottom
        }
    } else if (tray.left - mon.left).abs() <= (mon.right - tray.right).abs() {
        TaskbarEdge::Left
    } else {
        TaskbarEdge::Right
    }
}

/// Vertical taskbars: the lowest y the bar may use — the tray's top (when it
/// lies inside the taskbar), else the taskbar's bottom.
pub fn bottom_bound(tray: &RECT, notify: Option<RECT>) -> i32 {
    notify.map(|n| n.top).filter(|&t| t > tray.top && t <= tray.bottom).unwrap_or(tray.bottom)
}

/// Pure: the surface rect on any edge — horizontal: `x = tray.left .. notify.left − pad`;
/// vertical: `y = tray.top .. notify.top − pad`, full cross extent. The native tray stays free.
pub fn surface_rect_edge(tray: &RECT, notify: Option<RECT>, user_margin_l: f64, scale: f64, edge: TaskbarEdge) -> RECT {
    if !edge.is_vertical() {
        return surface_rect(tray, notify, user_margin_l, scale);
    }
    let pad = monitor::to_physical(CHEVRON_PAD + user_margin_l.max(0.0), scale.max(0.5));
    RECT { left: tray.left, top: tray.top, right: tray.right, bottom: (bottom_bound(tray, notify) - pad).max(tray.top) }
}

/// Vertical: the vertical player capsule's height while a track is loaded.
pub const V_PILL_H: f64 = 128.0;
/// Vertical capsule parts (offsets from its top): cover, progress, controls.
pub const V_COVER: f64 = 28.0;
pub const V_COVER_Y: f64 = 6.0;
pub const V_PROGRESS_Y: f64 = 38.0;
pub const V_CTRL: f64 = 26.0;
pub const V_PLAY_Y: f64 = 44.0;
pub const V_NEXT_Y: f64 = 72.0;
pub const V_MUTE_Y: f64 = 100.0;
/// Vertical Companion: `[❖]` 38 + this gap + the capsule.
pub const V_COMPANION_GAP: f64 = 6.0;

/// Pure: the islands' cross-axis column on a vertical surface `w_l` wide: `(x, width)`.
pub fn v_cross(w_l: f64) -> (f64, f64) {
    let iw = (w_l - 8.0).clamp(28.0, 42.0);
    (((w_l - iw) / 2.0).max(0.0), iw)
}

/// The vertical player capsule's length: `[♫]` 38 idle, `V_PILL_H` with a track.
pub fn v_capsule_h(expanded: bool) -> f64 {
    if expanded {
        V_PILL_H
    } else {
        BTN_W
    }
}

/// Vertical full surface: the top island's bottom (the capsule starts at `ISLAND_X`).
pub fn top_island_bottom(expanded: bool) -> f64 {
    ISLAND_X + v_capsule_h(expanded)
}

/// Pure: a zone inside the vertical capsule, `y_rel` from its top.
pub fn v_player_hit(y_rel: f64, expanded: bool) -> Option<HitZone> {
    if !(0.0..v_capsule_h(expanded)).contains(&y_rel) {
        return None;
    }
    if !expanded {
        return Some(HitZone::PlayerIcon);
    }
    let within = |y0: f64, len: f64| (y0..y0 + len).contains(&y_rel);
    Some(if within(V_COVER_Y, V_COVER) {
        HitZone::PlayerIcon
    } else if within(V_PLAY_Y, V_CTRL) {
        HitZone::PlayPause
    } else if within(V_NEXT_Y, V_CTRL) {
        HitZone::Next
    } else if within(V_MUTE_Y, V_CTRL) {
        HitZone::Mute
    } else {
        HitZone::PlayerBody
    })
}

/// Pure: hit test of a vertical full surface (`g` is laid out along y).
pub fn full_hit_test_v(x: f64, y: f64, w_l: f64, expanded: bool, g: &CenterGeom) -> Option<HitZone> {
    if !(0.0..w_l).contains(&x) || y < 0.0 {
        return None;
    }
    if (g.drawer_x..g.drawer_x + DRAWER_W).contains(&y) {
        return Some(HitZone::Drawer);
    }
    if let Some(oy) = g.overflow_x {
        if (oy..oy + OVERFLOW_W).contains(&y) {
            return Some(HitZone::Overflow);
        }
    }
    for i in 0..g.visible {
        let sy = g.slot_x(i);
        if (sy..sy + g.slot_w).contains(&y) {
            return Some(HitZone::App(i as u16));
        }
    }
    v_player_hit(y - ISLAND_X, expanded)
}

/// Vertical Companion bar length: 82 idle, 38 + 6 + `V_PILL_H` with a track.
pub fn companion_v_len(expanded: bool) -> f64 {
    BTN_W + V_COMPANION_GAP + v_capsule_h(expanded)
}

/// Pure: hit test of the vertical Companion bar (`[❖]` on top, the capsule below).
pub fn companion_v_hit(x: f64, y: f64, w_l: f64, expanded: bool) -> Option<HitZone> {
    if !(0.0..w_l).contains(&x) || y < 0.0 {
        return None;
    }
    if y < BTN_W {
        return Some(HitZone::Drawer);
    }
    v_player_hit(y - BTN_W - V_COMPANION_GAP, expanded)
}

/// Pure: the vertical Companion bar's physical rect: `len` along the taskbar
/// (`offset` from its top, or before the tray), `cross` wide, centred across.
pub fn companion_v_rect(tray: RECT, notify: Option<RECT>, anchor: TaskbarAnchor, offset_l: f64, len_l: f64, cross_l: f64, scale: f64) -> RECT {
    let s = scale.max(0.5);
    let (len, cross) = (monitor::to_physical(len_l, s), monitor::to_physical(cross_l, s));
    let off = monitor::to_physical(offset_l.max(0.0), s);
    let bb = bottom_bound(&tray, notify);
    let want = match anchor {
        TaskbarAnchor::Left => tray.top + off,
        TaskbarAnchor::Right => bb - len - off,
    };
    let top = want.min(bb - len).max(tray.top + monitor::to_physical(4.0, s));
    let left = tray.left + ((tray.right - tray.left) - cross) / 2;
    RECT { left, top, right: left + cross, bottom: top + len }
}

/// Pure: the offset (logical) a vertical Companion bar dragged to physical `top` stores.
pub fn offset_for_top(top: i32, tray: &RECT, notify: Option<RECT>, anchor: TaskbarAnchor, len_px: i32, scale: f64) -> i32 {
    let px = match anchor {
        TaskbarAnchor::Left => top - tray.top,
        TaskbarAnchor::Right => bottom_bound(tray, notify) - len_px - top,
    };
    (monitor::to_logical(px, scale).round() as i32).clamp(0, crate::drawer_config::TASKBAR_BAR_MAX_OFFSET)
}

pub const ISLAND_X: f64 = 10.0;
/// The player pill (`[♫]` cover · title · controls) — the Companion pill's width.
pub const PILL_W: f64 = ACTIVE_W - PLAYER_X;
pub const DRAWER_W: f64 = 40.0;
pub const DIVIDER_PAD: f64 = 6.0;
pub const DIVIDER_H: f64 = 18.0;
pub const SLOT_W: f64 = 40.0;
pub const SLOT_W_COMPACT: f64 = 32.0;
pub const SLOT_GAP: f64 = 4.0;
pub const ISLAND_GAP: f64 = 12.0;
pub const ICON: f64 = 24.0;
/// v4-Step 3: the `+N` overflow pill at the centre island's right end.
pub const OVERFLOW_W: f64 = 34.0;
/// Dragging an app slot starts after this many logical px.
pub const DRAG_THRESHOLD: f64 = 6.0;
/// Extra logical px kept free left of `TrayNotifyWnd` (its rect already holds
/// the `^` chevron on Win11 26300 — verified live; this is breathing room).
pub const CHEVRON_PAD: f64 = 4.0;

/// Pure: the surface's right edge (physical): the tray's left edge minus the
/// chevron pad and the user's margin, never left of the taskbar's left edge.
pub fn safe_surface_right(tray: &RECT, notify: Option<RECT>, chevron_pad_l: f64, user_margin_l: f64, scale: f64) -> i32 {
    let s = scale.max(0.5);
    let pad = monitor::to_physical(chevron_pad_l.max(0.0) + user_margin_l.max(0.0), s);
    (right_bound(tray, notify) - pad).max(tray.left)
}

/// Pure: the surface's physical rect (full taskbar height).
pub fn surface_rect(tray: &RECT, notify: Option<RECT>, user_margin_l: f64, scale: f64) -> RECT {
    RECT { left: tray.left, top: tray.top, right: safe_surface_right(tray, notify, CHEVRON_PAD, user_margin_l, scale), bottom: tray.bottom }
}

/// Island height + top inside a surface `h_l` tall.
pub fn island_y(h_l: f64) -> (f64, f64) {
    let ih = bar_height(h_l);
    (((h_l - ih) / 2.0).max(0.0), ih)
}

pub fn left_island_right(expanded: bool) -> f64 {
    ISLAND_X + if expanded { PILL_W } else { BTN_W }
}

/// Where the centre island's parts sit (logical, surface coordinates).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CenterGeom {
    pub x0: f64,
    pub drawer_x: f64,
    /// The divider's x (`None` without app slots).
    pub divider_x: Option<f64>,
    pub slots_x: f64,
    pub slot_w: f64,
    /// Slots that fit (the rest are listed by the `+N` pill).
    pub visible: usize,
    pub right: f64,
    /// v4-Step 3: apps behind the `+N` pill (0 = everything fits).
    pub overflow: usize,
    /// The `+N` pill's x (`Some` iff `overflow > 0`).
    pub overflow_x: Option<f64>,
}

impl CenterGeom {
    pub fn slot_x(&self, i: usize) -> f64 {
        self.slots_x + i as f64 * (self.slot_w + SLOT_GAP)
    }
}

fn island_w(n: usize, slot_w: f64) -> f64 {
    if n == 0 {
        DRAWER_W
    } else {
        DRAWER_W + 2.0 * DIVIDER_PAD + 1.0 + n as f64 * slot_w + (n - 1) as f64 * SLOT_GAP
    }
}

/// `visible` slots plus the `+N` pill.
fn island_w_overflow(visible: usize, slot_w: f64) -> f64 {
    let base = DRAWER_W + 2.0 * DIVIDER_PAD + 1.0 + OVERFLOW_W;
    if visible == 0 {
        base
    } else {
        base + visible as f64 * (slot_w + SLOT_GAP)
    }
}

/// Pure: the centre island for `n` app slots, centred on `center_x` (the
/// monitor's centre in surface coordinates) and clamped to
/// `[left_right + 12, surface_w − 12]`; slots shrink to 32 px, then overflow.
pub fn center_geom(surface_w: f64, center_x: f64, left_right: f64, n: usize) -> CenterGeom {
    let lo = left_right + ISLAND_GAP;
    let hi = (surface_w - ISLAND_GAP).max(lo);
    let avail = hi - lo;
    let (slot_w, visible) = if island_w(n, SLOT_W) <= avail {
        (SLOT_W, n)
    } else if island_w(n, SLOT_W_COMPACT) <= avail {
        (SLOT_W_COMPACT, n)
    } else {
        // Reserve the +N pill, then fit as many 32 px slots beside it as possible.
        let mut v = n;
        while v > 0 && island_w_overflow(v, SLOT_W_COMPACT) > avail {
            v -= 1;
        }
        (SLOT_W_COMPACT, v)
    };
    let overflow = n - visible;
    let w = if overflow > 0 { island_w_overflow(visible, slot_w) } else { island_w(visible, slot_w) };
    let x0 = (center_x - w / 2.0).min(hi - w).max(lo);
    let divider_x = (n > 0).then_some(x0 + DRAWER_W + DIVIDER_PAD);
    let slots_x = x0 + DRAWER_W + 2.0 * DIVIDER_PAD + 1.0;
    let overflow_x = (overflow > 0).then_some(slots_x + visible as f64 * (slot_w + SLOT_GAP));
    CenterGeom { x0, drawer_x: x0, divider_x, slots_x, slot_w, visible, right: x0 + w, overflow, overflow_x }
}

/// Pure hit test on the full surface (logical): the player island reuses the
/// Companion player's zones; `None` = the bare surface.
pub fn full_hit_test(x: f64, y: f64, h_l: f64, expanded: bool, g: &CenterGeom) -> Option<HitZone> {
    let (iy, ih) = island_y(h_l);
    if !(iy..iy + ih).contains(&y) || x < 0.0 {
        return None;
    }
    if (g.drawer_x..g.drawer_x + DRAWER_W).contains(&x) {
        return Some(HitZone::Drawer);
    }
    if let Some(ox) = g.overflow_x {
        if (ox..ox + OVERFLOW_W).contains(&x) {
            return Some(HitZone::Overflow);
        }
    }
    for i in 0..g.visible {
        let sx = g.slot_x(i);
        if (sx..sx + g.slot_w).contains(&x) {
            return Some(HitZone::App(i as u16));
        }
    }
    if (ISLAND_X..left_island_right(expanded)).contains(&x) {
        // The Companion bar's player starts at PLAYER_X.
        return hit_test(x - ISLAND_X + PLAYER_X, y - iy, expanded, ih).filter(|z| z.is_player());
    }
    None
}

/// Pure: the insertion index (`0..=n_pinned`) for a slot dragged to `x`.
pub fn drop_index(x: f64, g: &CenterGeom, n_pinned: usize) -> usize {
    let step = g.slot_w + SLOT_GAP;
    let raw = ((x - g.slots_x + SLOT_GAP / 2.0) / step + 0.5).floor();
    (raw.max(0.0) as usize).min(n_pinned)
}

/// Pure: the `to` index of `reorder(from, to)` for an insertion before `ins`.
pub fn reorder_target(from: usize, ins: usize) -> usize {
    if ins > from {
        ins - 1
    } else {
        ins
    }
}

/// Pure: moves pin `id` right before pin `before` (`None` = last); unknown ids are no-ops.
pub fn move_before(ids: &mut Vec<String>, id: &str, before: Option<&str>) {
    let Some(from) = ids.iter().position(|x| x == id) else { return };
    if before == Some(id) {
        return;
    }
    let item = ids.remove(from);
    let to = before.and_then(|b| ids.iter().position(|x| x == b)).unwrap_or(ids.len());
    ids.insert(to, item);
}

/// The insertion bar's x (logical) for insertion index `ins`.
pub fn insertion_x(g: &CenterGeom, ins: usize) -> f64 {
    g.slot_x(ins) - SLOT_GAP / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(l: i32, t: i32, rr: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: rr, bottom: b }
    }

    #[test]
    fn polish1_detects_all_four_edges() {
        let mon = r(0, 0, 3440, 1440);
        assert_eq!(detect_taskbar_edge(&r(0, 1392, 3440, 1440), &mon), TaskbarEdge::Bottom);
        assert_eq!(detect_taskbar_edge(&r(0, 0, 3440, 48), &mon), TaskbarEdge::Top);
        assert_eq!(detect_taskbar_edge(&r(0, 0, 48, 1440), &mon), TaskbarEdge::Left);
        assert_eq!(detect_taskbar_edge(&r(3392, 0, 3440, 1440), &mon), TaskbarEdge::Right);
        // Secondary monitor at negative coordinates, 150 % (72 px taskbar).
        let m2 = r(-2560, -300, 0, 1140);
        assert_eq!(detect_taskbar_edge(&r(-2560, 1068, 0, 1140), &m2), TaskbarEdge::Bottom);
        assert_eq!(detect_taskbar_edge(&r(-2560, -300, 0, -228), &m2), TaskbarEdge::Top);
        assert_eq!(detect_taskbar_edge(&r(-2560, -300, -2488, 1140), &m2), TaskbarEdge::Left);
        assert_eq!(detect_taskbar_edge(&r(-72, -300, 0, 1140), &m2), TaskbarEdge::Right);
        for e in [TaskbarEdge::Bottom, TaskbarEdge::Top, TaskbarEdge::Left, TaskbarEdge::Right] {
            assert_eq!(TaskbarEdge::from_u8(e.to_u8()), e);
        }
        assert!(TaskbarEdge::Left.is_vertical() && !TaskbarEdge::Top.is_vertical());
        assert_eq!(TaskbarEdge::Right.enter_from(), "Right");
    }

    #[test]
    fn polish1_surface_rect_keeps_the_tray_free_on_every_edge() {
        // Bottom / Top: up to notify.left - 4.
        let s = surface_rect_edge(&r(0, 1392, 3440, 1440), Some(r(3118, 1392, 3440, 1440)), 0.0, 1.0, TaskbarEdge::Bottom);
        assert_eq!(s, r(0, 1392, 3114, 1440));
        let s = surface_rect_edge(&r(0, 0, 3440, 48), Some(r(3118, 0, 3440, 48)), 0.0, 1.0, TaskbarEdge::Top);
        assert_eq!(s, r(0, 0, 3114, 48));
        // Left / Right: down to notify.top - 4 (6 px at 150 %).
        let s = surface_rect_edge(&r(0, 0, 72, 2160), Some(r(0, 1700, 72, 2160)), 0.0, 1.5, TaskbarEdge::Left);
        assert_eq!(s, r(0, 0, 72, 1694));
        let s = surface_rect_edge(&r(3392, 0, 3440, 1440), Some(r(3392, 1100, 3440, 1440)), 8.0, 1.0, TaskbarEdge::Right);
        assert_eq!(s, r(3392, 0, 3440, 1088));
        // A notify rect outside the taskbar is ignored.
        let s = surface_rect_edge(&r(0, 0, 48, 1440), Some(r(0, 0, 48, 1440)), 0.0, 1.0, TaskbarEdge::Left);
        assert_eq!(s.bottom, 1436);
    }

    #[test]
    fn polish1_vertical_layout_player_capsule_and_centre_island() {
        let (ix, iw) = v_cross(48.0);
        assert_eq!((ix, iw), (4.0, 40.0));
        assert_eq!(v_cross(80.0), (19.0, 42.0));
        assert_eq!(v_cross(30.0).1, 28.0);
        assert_eq!(top_island_bottom(false), ISLAND_X + 38.0);
        assert_eq!(top_island_bottom(true), ISLAND_X + V_PILL_H);
        // Centre island on the monitor's vertical centre (1440 tall, tray from 1100).
        let (h, cy) = (1096.0, 720.0);
        let g = center_geom(h, cy, top_island_bottom(true), 6);
        assert_eq!(g.overflow, 0);
        assert!((g.x0 + (g.right - g.x0) / 2.0 - cy).abs() < 1e-9);
        // Clamped below the player + 12 when the centre would collide.
        let g = center_geom(h, 100.0, top_island_bottom(true), 6);
        assert_eq!(g.x0, top_island_bottom(true) + ISLAND_GAP);
        // …and above surface_h - 12.
        let g = center_geom(h, 1090.0, top_island_bottom(true), 6);
        assert!((g.right - (h - ISLAND_GAP)).abs() < 1e-9);
        // Short screen: 32 px slots, then +N.
        let g = center_geom(700.0, 350.0, top_island_bottom(true), 40);
        assert_eq!(g.slot_w, SLOT_W_COMPACT);
        assert!(g.overflow > 0 && g.visible + g.overflow == 40);
        assert!(g.overflow_x.unwrap() + OVERFLOW_W <= 700.0 - ISLAND_GAP + 1e-9);
    }

    #[test]
    fn polish1_vertical_hit_test_and_drop_index() {
        let (w, h) = (48.0, 1096.0);
        let g = center_geom(h, 548.0, top_island_bottom(true), 3);
        let x = 24.0;
        assert_eq!(full_hit_test_v(x, g.drawer_x + 5.0, w, true, &g), Some(HitZone::Drawer));
        assert_eq!(full_hit_test_v(x, g.slot_x(2) + 10.0, w, true, &g), Some(HitZone::App(2)));
        assert_eq!(full_hit_test_v(x, ISLAND_X + V_COVER_Y + 4.0, w, true, &g), Some(HitZone::PlayerIcon));
        assert_eq!(full_hit_test_v(x, ISLAND_X + V_PLAY_Y + 4.0, w, true, &g), Some(HitZone::PlayPause));
        assert_eq!(full_hit_test_v(x, ISLAND_X + V_NEXT_Y + 4.0, w, true, &g), Some(HitZone::Next));
        assert_eq!(full_hit_test_v(x, ISLAND_X + V_MUTE_Y + 4.0, w, true, &g), Some(HitZone::Mute));
        assert_eq!(full_hit_test_v(x, ISLAND_X + V_PROGRESS_Y + 1.0, w, true, &g), Some(HitZone::PlayerBody));
        assert_eq!(full_hit_test_v(x, ISLAND_X + 20.0, w, false, &g), Some(HitZone::PlayerIcon));
        assert_eq!(full_hit_test_v(x, ISLAND_X + 60.0, w, false, &g), None, "below the idle [♫]");
        assert_eq!(full_hit_test_v(60.0, g.drawer_x + 5.0, w, true, &g), None, "outside the surface");
        let g = center_geom(700.0, 350.0, top_island_bottom(true), 40);
        assert_eq!(full_hit_test_v(x, g.overflow_x.unwrap() + 3.0, w, true, &g), Some(HitZone::Overflow));
        // Vertical drag: the same main-axis math along y.
        let g = center_geom(h, 548.0, top_island_bottom(true), 5);
        assert_eq!(drop_index(g.slot_x(0) + 2.0, &g, 5), 0);
        assert_eq!(drop_index(g.slot_x(3) + g.slot_w - 2.0, &g, 5), 4);
        assert_eq!(drop_index(g.slot_x(4) + 39.0, &g, 3), 3, "clamped to the pinned run");
    }

    #[test]
    fn polish1_vertical_companion_bar() {
        assert_eq!((companion_v_len(false), companion_v_len(true)), (82.0, 38.0 + 6.0 + V_PILL_H));
        assert_eq!(companion_v_hit(10.0, 20.0, 40.0, false), Some(HitZone::Drawer));
        assert_eq!(companion_v_hit(10.0, 50.0, 40.0, false), Some(HitZone::PlayerIcon));
        assert_eq!(companion_v_hit(10.0, 44.0 + V_MUTE_Y + 2.0, 40.0, true), Some(HitZone::Mute));
        assert_eq!(companion_v_hit(10.0, 41.0, 40.0, true), None, "the gap");
        let tray = r(0, 0, 48, 1440);
        let notify = Some(r(0, 1100, 48, 1440));
        let a = companion_v_rect(tray, notify, TaskbarAnchor::Left, 12.0, 82.0, 40.0, 1.0);
        assert_eq!(a, r(4, 12, 44, 94));
        let b = companion_v_rect(tray, notify, TaskbarAnchor::Right, 0.0, 82.0, 40.0, 1.0);
        assert_eq!((b.top, b.bottom), (1018, 1100));
        assert_eq!(offset_for_top(a.top, &tray, notify, TaskbarAnchor::Left, 82, 1.0), 12);
        assert_eq!(offset_for_top(b.top - 30, &tray, notify, TaskbarAnchor::Right, 82, 1.0), 30);
    }

    #[test]
    fn safe_right_keeps_the_tray_and_chevron_free() {
        let tray = r(0, 1392, 3440, 1440);
        let notify = Some(r(3100, 1392, 3440, 1440));
        assert_eq!(safe_surface_right(&tray, notify, 4.0, 0.0, 1.0), 3096);
        assert_eq!(safe_surface_right(&tray, notify, 4.0, 20.0, 1.0), 3076);
        // 150 %: pads scale.
        assert_eq!(safe_surface_right(&tray, notify, 4.0, 20.0, 1.5), 3100 - 36);
        // No tray rect: the taskbar's right end minus the pads.
        assert_eq!(safe_surface_right(&tray, None, 4.0, 0.0, 1.0), 3436);
        // Never crosses the taskbar's left edge.
        assert_eq!(safe_surface_right(&r(0, 0, 100, 48), Some(r(5, 0, 100, 48)), 4.0, 160.0, 1.0), 0);
        // Negative coordinates (a left secondary monitor).
        assert_eq!(safe_surface_right(&r(-1920, 1032, 0, 1080), Some(r(-300, 1032, 0, 1080)), 4.0, 0.0, 1.0), -304);
        let s = surface_rect(&tray, notify, 0.0, 1.0);
        assert_eq!((s.left, s.top, s.right, s.bottom), (0, 1392, 3096, 1440));
    }

    #[test]
    fn center_island_centres_on_the_monitor_at_3440_1920_1280() {
        for (mon_w, tray_w) in [(3440.0, 3100.0), (1920.0, 1700.0), (1280.0, 1080.0)] {
            let g = center_geom(tray_w, mon_w / 2.0, left_island_right(false), 5);
            let w = DRAWER_W + 13.0 + 5.0 * SLOT_W + 4.0 * SLOT_GAP;
            assert_eq!(g.right - g.x0, w, "{mon_w}");
            assert_eq!(g.x0, mon_w / 2.0 - w / 2.0, "{mon_w}: centred");
            assert_eq!((g.visible, g.slot_w), (5, SLOT_W));
            assert_eq!(g.divider_x, Some(g.x0 + 46.0));
            assert_eq!(g.slots_x, g.x0 + 53.0);
            assert_eq!(g.slot_x(1), g.slots_x + 44.0);
        }
    }

    #[test]
    fn center_island_clamps_right_of_the_player_and_compresses() {
        // A playing pill (right 278) on a narrow 800 px surface centred at 400.
        let g = center_geom(800.0, 300.0, left_island_right(true), 3);
        assert_eq!(g.x0, 290.0, "clamped to pill right + 12");
        let g = center_geom(800.0, 790.0, left_island_right(true), 3);
        assert_eq!(g.right, 788.0, "clamped to surface width - 12");
        // Too many apps: 32 px slots, then overflow.
        let g = center_geom(800.0, 400.0, left_island_right(true), 30);
        assert_eq!(g.slot_w, SLOT_W_COMPACT);
        assert_eq!((g.visible, g.overflow), (11, 19), "the +N pill takes a slot's room");
        assert!(g.overflow_x.is_some());
        assert!(g.right <= 800.0 - ISLAND_GAP + 1e-9);
        assert!(g.x0 >= 290.0);
        // Exactly the 40 px fit stays at 40.
        let g = center_geom(3100.0, 1720.0, 48.0, 20);
        assert_eq!((g.slot_w, g.visible), (SLOT_W, 20));
        // No apps: just [❖], no divider.
        let g = center_geom(1700.0, 960.0, 48.0, 0);
        assert_eq!((g.x0, g.right, g.divider_x, g.visible), (940.0, 980.0, None, 0));
    }

    #[test]
    fn full_hit_test_routes_islands_at_100_and_150_percent() {
        for h_l in [48.0, 40.0] {
            let g = center_geom(1700.0, 960.0, left_island_right(false), 3);
            let (iy, ih) = island_y(h_l);
            let y = iy + ih / 2.0;
            assert_eq!(full_hit_test(g.drawer_x + 5.0, y, h_l, false, &g), Some(HitZone::Drawer));
            assert_eq!(full_hit_test(g.slot_x(0) + 1.0, y, h_l, false, &g), Some(HitZone::App(0)));
            assert_eq!(full_hit_test(g.slot_x(2) + 39.0, y, h_l, false, &g), Some(HitZone::App(2)));
            assert_eq!(full_hit_test(g.slot_x(1) - 2.0, y, h_l, false, &g), None, "slot gap");
            assert_eq!(full_hit_test(20.0, y, h_l, false, &g), Some(HitZone::PlayerIcon));
            assert_eq!(full_hit_test(5.0, y, h_l, false, &g), None);
            assert_eq!(full_hit_test(600.0, y, h_l, false, &g), None, "bare surface");
            assert_eq!(full_hit_test(20.0, iy - 1.0, h_l, false, &g), None, "above the island");
        }
        // Playing: the pill's controls map like the Companion bar's.
        let g = center_geom(1700.0, 960.0, left_island_right(true), 1);
        let y = 24.0;
        let d = ISLAND_X - PLAYER_X;
        assert_eq!(full_hit_test(213.0 + d, y, 48.0, true, &g), Some(HitZone::Prev));
        assert_eq!(full_hit_test(241.0 + d, y, 48.0, true, &g), Some(HitZone::PlayPause));
        assert_eq!(full_hit_test(297.0 + d, y, 48.0, true, &g), Some(HitZone::Mute));
        assert_eq!(full_hit_test(150.0 + d, y, 48.0, true, &g), Some(HitZone::PlayerBody));
        assert_eq!(full_hit_test(ISLAND_X + PILL_W + 1.0, y, 48.0, true, &g), None);
    }

    #[test]
    fn drag_drop_index_and_reorder_target() {
        let g = center_geom(1700.0, 960.0, 48.0, 5);
        // Over the left half of slot 0 → before 0; right half → after 0.
        assert_eq!(drop_index(g.slot_x(0) + 5.0, &g, 4), 0);
        assert_eq!(drop_index(g.slot_x(0) + 30.0, &g, 4), 1);
        assert_eq!(drop_index(g.slot_x(2) + 21.0, &g, 4), 3);
        assert_eq!(drop_index(g.x0 - 100.0, &g, 4), 0);
        assert_eq!(drop_index(g.slot_x(4) + 39.0, &g, 4), 4, "clamped to the pinned count");
        assert_eq!(reorder_target(0, 3), 2);
        assert_eq!(reorder_target(3, 0), 0);
        assert_eq!(reorder_target(2, 2), 2);
        assert_eq!(reorder_target(2, 3), 2, "dropped right after itself: no move");
        assert_eq!(insertion_x(&g, 1), g.slot_x(1) - 2.0);
    }

    #[test]
    fn v4_step3_overflow_pill_only_when_32px_slots_do_not_fit() {
        // Fits at 40 px.
        let g = center_geom(1700.0, 960.0, 48.0, 10);
        assert_eq!((g.slot_w, g.visible, g.overflow, g.overflow_x), (SLOT_W, 10, 0, None));
        // Fits only at 32 px: avail 1700-12-60 = 1628; 40 px needs 53+n*44-4, 32 px 53+n*36-4.
        let n = 40;
        let g = center_geom(1700.0, 850.0, 48.0, n);
        assert!(island_w(n, SLOT_W) > 1628.0 && island_w(n, SLOT_W_COMPACT) <= 1628.0);
        assert_eq!((g.slot_w, g.visible, g.overflow, g.overflow_x), (SLOT_W_COMPACT, n, 0, None));
        // 25 apps on a 1280 px monitor with a playing pill (tray from ~1060).
        let (surface_w, left_right) = (1056.0, left_island_right(true));
        let g = center_geom(surface_w, 640.0, left_right, 25);
        assert_eq!(g.visible + g.overflow, 25);
        assert!(g.overflow > 0 && g.visible > 0);
        let ox = g.overflow_x.unwrap();
        assert!(ox >= left_right + ISLAND_GAP && ox + OVERFLOW_W <= surface_w - ISLAND_GAP + 1e-9);
        assert_eq!(ox, g.slot_x(g.visible));
        assert!(g.right <= surface_w - ISLAND_GAP + 1e-9 && g.x0 >= left_right + ISLAND_GAP);
        // Hit test: the pill, the last visible slot.
        let y = 24.0;
        assert_eq!(full_hit_test(ox + 10.0, y, 48.0, true, &g), Some(HitZone::Overflow));
        assert_eq!(full_hit_test(g.slot_x(g.visible - 1) + 5.0, y, 48.0, true, &g), Some(HitZone::App((g.visible - 1) as u16)));
        // Extreme: no room for any slot — just the pill, still listing everything.
        let g = center_geom(400.0, 200.0, left_island_right(true), 5);
        assert_eq!((g.visible, g.overflow), (0, 5));
        assert!(g.divider_x.is_some());
    }

    #[test]
    fn move_before_reorders_pins_by_id() {
        let mut v: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        move_before(&mut v, "a", Some("d"));
        assert_eq!(v, ["b", "c", "a", "d"]);
        move_before(&mut v, "d", Some("b"));
        assert_eq!(v, ["d", "b", "c", "a"]);
        move_before(&mut v, "b", None);
        assert_eq!(v, ["d", "c", "a", "b"]);
        move_before(&mut v, "zz", Some("d"));
        move_before(&mut v, "c", Some("c"));
        move_before(&mut v, "c", Some("gone"));
        assert_eq!(v, ["d", "a", "b", "c"], "unknown target → last");
    }
}
