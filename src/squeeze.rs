//! Editor overlap extension: gimballed engines (layer bit 4) vs internal modules (layer bit 2).
//!
//! Mirrors the relevant checks of `Body_FindNearestPartInRange 0x14004a560`, but uses
//! `effective_layer(l) = l | ((l & 0x4) >> 1)` and only adds pairs whose vanilla layers did not
//! intersect, so nothing the vanilla scan already accepted or rejected changes.

use std::ptr;

const BODY_ARRAY: usize = 0x143a33c90;
const BODY_ARRAY_COUNT: usize = 0x143a51150;
const IS_IN_EDITOR: usize = 0x1403ef368;
const BODY_ARRAY_LIMIT: usize = 15000;
const HELD_COUNT: usize = 0x1439e92ac;
const HELD_BODIES: usize = 0x1439e9408;
const HELD_STRIDE: usize = 0x18;
const MAX_HELD: usize = 512;

static GATE_LOG_BUDGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

const CODE: usize = 0x28;
const STATE: usize = 0x48;
const MASTER: usize = 0x88;
const CHILDREN: usize = 0x100;
const LAYER: usize = 0x1f0;

static LOG_BUDGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn log_once(format: std::fmt::Arguments<'_>) {
    let used = LOG_BUDGET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if used < 100 {
        log::info!("{}", format);
    }
}

pub(crate) fn effective_layer(layer: u32) -> u32 {
    layer | ((layer & 0x4) >> 1)
}

/// True when the pair is exactly the layer gap this fix closes: the vanilla masks do not
/// intersect, but giving bit-4 (engine/weapon) parts bit-2 makes them intersect.
pub(crate) fn is_extra_collision(this_layer: u32, other_layer: u32) -> bool {
    this_layer & other_layer == 0 && effective_layer(this_layer) & effective_layer(other_layer) != 0
}

unsafe fn read_u8(address: *const u8, offset: usize) -> u8 {
    // SAFETY: caller guarantees the body is live and the field is inside the object.
    unsafe { *address.add(offset) }
}

unsafe fn read_u32(address: *const u8, offset: usize) -> u32 {
    // SAFETY: same as read_u8; unaligned read avoids assuming field alignment.
    unsafe { std::ptr::read_unaligned(address.add(offset).cast::<u32>()) }
}

unsafe fn read_usize(address: *const u8, offset: usize) -> usize {
    // SAFETY: same as read_u8.
    unsafe { std::ptr::read_unaligned(address.add(offset).cast::<usize>()) }
}

unsafe fn is_active(body: *const u8) -> bool {
    // Body_FindNearestPartInRange calls the virtual +0x78 (Node_IsStateActive); the concrete
    // implementation is `state >= 2` and all our bodies are Body/Frame/Creature.
    // SAFETY: body points at a live Node-derived object.
    unsafe { std::ptr::read_unaligned(body.add(STATE).cast::<i32>()) >= 2 }
}

unsafe fn is_body_code(body: *const u8) -> bool {
    // SAFETY: body is live.
    unsafe { read_u8(body, CODE) & 0x0f == 0x0f }
}

unsafe fn is_frame_code(body: *const u8) -> bool {
    // SAFETY: body is live.
    unsafe { read_u8(body, CODE) & 0x1f == 0x1f }
}

unsafe fn shape_overlap(this: *const u8, other: *const u8) -> bool {
    // Body_ShapeDistance: virtual +0x1b8, bool(this, other). Returns false when either body
    // has no fixture, and can also be wrong when a live editor part keeps a stale own b2Body
    // while its fixture lives on a Frame body (observed: generator b2b/b2f mismatch, overlap=false).
    // SAFETY: this points at a live Node; its first word is the vtable.
    let vtable = unsafe { std::ptr::read_unaligned(this.cast::<usize>()) };
    if vtable != 0 {
        // SAFETY: slot +0x1b8 is the recorded shape-distance method in every Body-derived vtable.
        let target =
            unsafe { std::ptr::read_unaligned((vtable as *const u8).add(0x1b8).cast::<usize>()) };
        if target != 0 {
            // SAFETY: Windows x64 free-function convention matches the game's member call ABI.
            let shape_distance: extern "C" fn(*const u8, *const u8) -> u8 =
                unsafe { std::mem::transmute(target) };
            if shape_distance(this, other) != 0 {
                return true;
            }
        }
    }
    // Geometry fallback from the mesh vertices transformed to world space by the body's own
    // virtual +0xe8 (get_world_pos).
    unsafe { mesh_overlap(this, other) }
}

const MESH: usize = 0x1b8;
const MESH_VERTICES: usize = 0x48;
const MESH_COUNT: usize = 0x50;
/// Half extent of the synthetic 2x2 engine footprint (matches the vanilla `MDL_FERMA2X2` mesh).
const ENGINE_BOX_HALF: f32 = 3.429;

fn engine_like(layer: u32) -> bool {
    layer & 0x4 != 0 && layer & 0x2 == 0
}

fn module_like(layer: u32) -> bool {
    layer & 0x2 != 0 && layer & 0x4 == 0
}

unsafe fn get_world_point(body: *const u8, x: f32, y: f32) -> Option<(f32, f32)> {
    // The virtual +0xe8 takes a point in body-local space and replaces it with world space.
    let vtable = unsafe { std::ptr::read_unaligned(body.cast::<usize>()) };
    if vtable == 0 {
        return None;
    }
    let target =
        unsafe { std::ptr::read_unaligned((vtable as *const u8).add(0xe8).cast::<usize>()) };
    if target == 0 {
        return None;
    }
    let get_world_pos: extern "C" fn(*const u8, *mut [f32; 2]) =
        unsafe { std::mem::transmute(target) };
    let mut point = [x, y];
    get_world_pos(body, &mut point);
    Some((point[0], point[1]))
}

unsafe fn world_polygon(body: *const u8) -> Option<[(f32, f32); 8]> {
    // SAFETY: body is live; mesh pointer may be null.
    let mesh = unsafe { std::ptr::read_unaligned(body.add(MESH).cast::<usize>()) };
    if mesh == 0 {
        return None;
    }
    // SAFETY: Mesh+0x50 vertex count, Mesh+0x48 pointer to Vec2 float pairs.
    let count =
        unsafe { std::ptr::read_unaligned((mesh as *const u8).add(MESH_COUNT).cast::<i32>()) };
    if count <= 0 {
        return None;
    }
    let count = (count as usize).min(8);
    let vertices = unsafe {
        std::ptr::read_unaligned((mesh as *const u8).add(MESH_VERTICES).cast::<*const f32>())
    };
    if vertices.is_null() {
        return None;
    }
    let mut polygon = [(0.0f32, 0.0f32); 8];
    for index in 0..count {
        // SAFETY: mesh has `count` Vec2 entries.
        let x = unsafe { *vertices.add(index * 2) };
        let y = unsafe { *vertices.add(index * 2 + 1) };
        polygon[index] = unsafe { get_world_point(body, x, y) }?;
    }
    Some(polygon)
}

/// Engine-vs-internal-module test: the engine uses a synthetic 2x2 footprint (like a layer-2
/// child box) instead of its tall 3-block mesh, so a generator in the adjacent 2x2 block is
/// allowed while modules sharing the engine's 2x2 footprint are still rejected. Guns/engines
/// keep using the vanilla full-mesh layer-4/layer-6 overlap path.
unsafe fn engine_box_overlap(engine: *const u8, module: *const u8) -> bool {
    const H: f32 = ENGINE_BOX_HALF;
    let Some(box_poly) = (unsafe {
        let p0 = get_world_point(engine, -H, -H);
        let p1 = get_world_point(engine, H, -H);
        let p2 = get_world_point(engine, H, H);
        let p3 = get_world_point(engine, -H, H);
        match (p0, p1, p2, p3) {
            (Some(a), Some(b), Some(c), Some(d)) => Some([a, b, c, d]),
            _ => None,
        }
    }) else {
        return false;
    };
    let Some(mesh) = (unsafe { world_polygon(module) }) else {
        return false;
    };
    let count = unsafe { mesh_vertex_count(module) };
    if count < 3 {
        return false;
    }
    polygons_overlap(&box_poly, &mesh[..count])
}

unsafe fn mesh_overlap(this: *const u8, other: *const u8) -> bool {
    let (Some(a), Some(b)) = (unsafe { world_polygon(this) }, unsafe {
        world_polygon(other)
    }) else {
        return false;
    };
    // Count: both polygons are mostly 3-8 vertices; trailing zeros would form a bogus vertex,
    // so pass only the real vertex counts.
    let a_count = unsafe { mesh_vertex_count(this) };
    let b_count = unsafe { mesh_vertex_count(other) };
    if a_count < 3 || b_count < 3 {
        return false;
    }
    let overlap = polygons_overlap(&a[..a_count], &b[..b_count]);
    let inside = |p: &[(f32, f32)]| {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(x, y) in p {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        (min_x, min_y, max_x, max_y)
    };
    let (ax0, ay0, ax1, ay1) = inside(&a[..a_count]);
    let (bx0, by0, bx1, by1) = inside(&b[..b_count]);
    let boxes_touch = ax0 <= bx1 && bx0 <= ax1 && ay0 <= by1 && by0 <= ay1;
    if overlap || boxes_touch {
        log_once(format_args!(
            "hf_no_squeeze: mesh this={this:p} raw=({},{}) bbox=({ax0:.2},{ay0:.2},{ax1:.2},{ay1:.2}) \
             cand={other:p} raw=({},{}) bbox=({bx0:.2},{by0:.2},{bx1:.2},{by1:.2}) overlap={overlap}",
            unsafe { std::ptr::read_unaligned(this.add(0x128).cast::<f32>()) },
            unsafe { std::ptr::read_unaligned(this.add(0x12c).cast::<f32>()) },
            unsafe { std::ptr::read_unaligned(other.add(0x128).cast::<f32>()) },
            unsafe { std::ptr::read_unaligned(other.add(0x12c).cast::<f32>()) },
        ));
    }
    overlap
}

unsafe fn mesh_vertex_count(body: *const u8) -> usize {
    // SAFETY: body is live; mesh pointer may be null.
    let mesh = unsafe { std::ptr::read_unaligned(body.add(MESH).cast::<usize>()) };
    if mesh == 0 {
        return 0;
    }
    // SAFETY: Mesh+0x50 vertex count.
    let count =
        unsafe { std::ptr::read_unaligned((mesh as *const u8).add(MESH_COUNT).cast::<i32>()) };
    if count <= 0 {
        0
    } else {
        (count as usize).min(8)
    }
}

fn polygons_overlap(a: &[(f32, f32)], b: &[(f32, f32)]) -> bool {
    const EPS: f32 = 1.0e-4;
    for polygon in [a, b] {
        for index in 0..polygon.len() {
            let (x1, y1) = polygon[index];
            let (x2, y2) = polygon[(index + 1) % polygon.len()];
            let nx = -(y2 - y1);
            let ny = x2 - x1;
            let (mut min_a, mut max_a) = (f32::INFINITY, f32::NEG_INFINITY);
            for &(x, y) in a {
                let p = x * nx + y * ny;
                min_a = min_a.min(p);
                max_a = max_a.max(p);
            }
            let (mut min_b, mut max_b) = (f32::INFINITY, f32::NEG_INFINITY);
            for &(x, y) in b {
                let p = x * nx + y * ny;
                min_b = min_b.min(p);
                max_b = max_b.max(p);
            }
            if max_a < min_b - EPS || max_b < min_a - EPS {
                return false;
            }
        }
    }
    true
}

/// The pair gate for a candidate body: the extra layer rule plus geometry. The vanilla owner
/// filter is deliberately not applied: an engine and an internal module never legally overlap,
/// whatever owner links an editor pickup left behind.
unsafe fn candidate_matches(this: *const u8, candidate: *const u8) -> bool {
    if candidate.is_null() || candidate == this {
        return false;
    }
    // SAFETY: live body fields.
    let this_layer = unsafe { read_u32(this, LAYER) };
    let candidate_layer = unsafe { read_u32(candidate, LAYER) };
    if !is_extra_collision(this_layer, candidate_layer) {
        return false;
    }
    let overlap = if engine_like(this_layer) && module_like(candidate_layer) {
        unsafe { engine_box_overlap(this, candidate) }
    } else if engine_like(candidate_layer) && module_like(this_layer) {
        unsafe { engine_box_overlap(candidate, this) }
    } else {
        unsafe { shape_overlap(this, candidate) }
    };
    if overlap {
        log_once(format_args!(
            "hf_no_squeeze: EXTRA OVERLAP engine/module this={this:p} l={this_layer} cand={candidate:p} l={candidate_layer}"
        ));
    }
    overlap
}

unsafe fn check_frame_children(this: *const u8, frame: *const u8) -> *const u8 {
    // Node children: frame+0x100 -> sentinel; sentinel->next = head; node+0 = next,
    // node+0x10 = child pointer (as walked by Body_FindNearestPartInRange).
    // SAFETY: frame is a live Frame.
    let sentinel = unsafe { read_usize(frame, CHILDREN) } as *const u8;
    if sentinel.is_null() {
        return ptr::null();
    }
    // SAFETY: sentinel is the intrusive list head.
    let mut node = unsafe { read_usize(sentinel, 0) } as *const u8;
    let mut steps = 0usize;
    while !node.is_null() && node != sentinel && steps < 4096 {
        // SAFETY: node is an intrusive list entry.
        let child = unsafe { read_usize(node, 0x10) } as *const u8;
        if !child.is_null()
            && unsafe { is_body_code(child) }
            && unsafe { candidate_matches(this, child) }
        {
            return child;
        }
        // SAFETY: next pointer of the list entry.
        node = unsafe { read_usize(node, 0) } as *const u8;
        steps += 1;
    }
    ptr::null()
}

unsafe fn check_frame_children_excluding(
    this: *const u8,
    frame: *const u8,
    held: &[usize],
) -> *const u8 {
    // SAFETY: frame is a live Frame.
    let sentinel = unsafe { read_usize(frame, CHILDREN) } as *const u8;
    if sentinel.is_null() {
        return ptr::null();
    }
    // SAFETY: sentinel is the intrusive list head.
    let mut node = unsafe { read_usize(sentinel, 0) } as *const u8;
    let mut steps = 0usize;
    while !node.is_null() && node != sentinel && steps < 4096 {
        // SAFETY: node is an intrusive list entry.
        let child = unsafe { read_usize(node, 0x10) } as *const u8;
        if !child.is_null()
            && !held.contains(&(child as usize))
            && unsafe { is_body_code(child) }
            && unsafe { candidate_matches(this, child) }
        {
            return child;
        }
        // SAFETY: next pointer of the list entry.
        node = unsafe { read_usize(node, 0) } as *const u8;
        steps += 1;
    }
    ptr::null()
}

/// Attach gate called before `Editor_AttachPartToBody`.
///
/// Returns 1 to allow the attach, 0 to reject it. Checks every held body in `DAT_1439e9408`
/// against every non-held scene body (flat array and Frame children) with the same extra
/// engine-vs-layer-2 mesh test.
///
/// # Safety
/// Must run on the game thread with live editor globals.
pub(crate) unsafe extern "C" fn attach_gate() -> u8 {
    // SAFETY: global set by editor entry/exit.
    if unsafe { *((IS_IN_EDITOR as *const u8).cast::<u8>()) } == 0 {
        return 1;
    }
    // SAFETY: editor held-list count/pool globals.
    let count = unsafe { std::ptr::read_unaligned((HELD_COUNT as *const u8).cast::<i32>()) };
    if count <= 0 || count as usize > MAX_HELD {
        return 1;
    }
    let count = count as usize;
    let mut held = [0usize; MAX_HELD];
    for (index, slot) in held.iter_mut().take(count).enumerate() {
        // SAFETY: entries stride 0x18, body pointer at +0.
        *slot = unsafe {
            std::ptr::read_unaligned((HELD_BODIES as *const usize).add(index * (HELD_STRIDE / 8)))
        };
    }
    let initial_count = count;
    let gate_logs = GATE_LOG_BUDGET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

    // Expand held entries: the held list often contains only the assembly's Frame, while the
    // module/engine mounted on it are Frame children (same list walk as the vanilla subtree scan).
    let mut expanded = [0usize; MAX_HELD];
    let mut expanded_count = 0usize;
    for &raw in &held[..initial_count] {
        unsafe { collect_held_body(raw, &mut expanded, &mut expanded_count) };
    }
    if expanded_count == 0 {
        return 1;
    }
    let held = &expanded[..expanded_count];
    if gate_logs < 10 {
        let first = held[0] as *const u8;
        let (code, layer, active) = (
            unsafe { read_u8(first, CODE) },
            unsafe { read_u32(first, LAYER) },
            unsafe { is_active(first) },
        );
        log::info!(
            "hf_no_squeeze: attach_gate held={expanded_count} (raw={initial_count}) first={:#x} \
             code={code:#x} l={layer} active={active}",
            held[0]
        );
    }

    // SAFETY: flat body array/count are game globals.
    let scene_count =
        (unsafe { std::ptr::read_unaligned((BODY_ARRAY_COUNT as *const u8).cast::<u32>()) }
            as usize)
            .min(BODY_ARRAY_LIMIT);

    for &held_raw in held {
        if held_raw == 0 {
            continue;
        }
        let body = held_raw as *const u8;
        // SAFETY: held entries are live Bodies.
        if !unsafe { is_active(body) } || !unsafe { is_body_code(body) } {
            continue;
        }
        // SAFETY: live Body field.
        let layer = unsafe { read_u32(body, LAYER) };
        if layer & 0x6 == 0 {
            continue;
        }
        // SAFETY: live Body field.
        let master = unsafe { read_usize(body, MASTER) } as *const u8;
        let master_is_frame = !master.is_null() && unsafe { is_frame_code(master) };
        for index in 0..scene_count {
            // SAFETY: flat array.
            let candidate =
                unsafe { std::ptr::read_unaligned((BODY_ARRAY as *const usize).add(index)) }
                    as *const u8;
            if candidate.is_null() || candidate == body || held.contains(&(candidate as usize)) {
                continue;
            }
            if master_is_frame && candidate == master {
                continue;
            }
            // SAFETY: live body in the array.
            if !unsafe { is_active(candidate) } || !unsafe { is_body_code(candidate) } {
                continue;
            }
            let found = if unsafe { is_frame_code(candidate) } {
                // SAFETY: Frame expansion.
                unsafe { check_frame_children_excluding(body, candidate, held) }
            } else if unsafe { candidate_matches(body, candidate) } {
                candidate
            } else {
                ptr::null()
            };
            if !found.is_null() {
                log::info!("hf_no_squeeze: ATTACH REJECT held={body:p} l={layer} cand={found:p}");
                return 0;
            }
        }
    }
    1
}

unsafe fn collect_held_body(raw: usize, out: &mut [usize; MAX_HELD], count: &mut usize) {
    if raw == 0 || *count >= MAX_HELD {
        return;
    }
    if out[..*count].contains(&raw) {
        return;
    }
    let body = raw as *const u8;
    // SAFETY: held entries / children are live nodes.
    if !unsafe { is_body_code(body) } {
        return;
    }
    out[*count] = raw;
    *count += 1;
    if *count >= MAX_HELD {
        return;
    }
    // SAFETY: Node children sentinel at +0x100 (Frame children list).
    let sentinel = unsafe { read_usize(body, CHILDREN) } as *const u8;
    if sentinel.is_null() {
        return;
    }
    // SAFETY: intrusive list head.
    let mut node = unsafe { read_usize(sentinel, 0) } as *const u8;
    let mut steps = 0usize;
    while !node.is_null() && node != sentinel && steps < 4096 && *count < MAX_HELD {
        // SAFETY: list entry child pointer at +0x10.
        let child = unsafe { read_usize(node, 0x10) };
        if child != 0 {
            unsafe { collect_held_body(child, out, count) };
        }
        // SAFETY: next pointer at +0.
        node = unsafe { read_usize(node, 0) } as *const u8;
        steps += 1;
    }
}

/// Looks for a vanilla-invisible engine/module overlap when the vanilla `vtable+0x1b0` scan
/// returned nothing.
unsafe fn find_extra_overlap(this: *const u8) -> *const u8 {
    // SAFETY: this is the moved body passed to Body_FindNearestPartInRange.
    let master = unsafe { read_usize(this, MASTER) } as *const u8;
    let master_is_frame = !master.is_null() && unsafe { is_frame_code(master) };

    // SAFETY: the flat body array and count are the game's own globals, rebuilt each frame.
    let count = (unsafe { std::ptr::read_unaligned((BODY_ARRAY_COUNT as *const u8).cast::<u32>()) }
        as usize)
        .min(BODY_ARRAY_LIMIT);

    for index in 0..count {
        // SAFETY: array has at least `count` entries per the game's rebuild.
        let candidate = unsafe { std::ptr::read_unaligned((BODY_ARRAY as *const usize).add(index)) }
            as *const u8;
        if candidate.is_null() || candidate == this {
            continue;
        }
        if master_is_frame && candidate == master {
            continue;
        }
        // SAFETY: live body in the array.
        if !unsafe { is_active(candidate) } || !unsafe { is_body_code(candidate) } {
            continue;
        }
        if unsafe { is_frame_code(candidate) } {
            // SAFETY: a Frame is a live Body-derived object and can be expanded.
            let found = unsafe { check_frame_children(this, candidate) };
            if !found.is_null() {
                return found;
            }
        } else if unsafe { candidate_matches(this, candidate) } {
            return candidate;
        }
    }
    ptr::null()
}

/// Callback invoked by the wrapped `Editor_MergeBodiesAtCursor` call site.
///
/// `body` is the moved body, `original` the vanilla `Body_FindNearestPartInRange` result.
/// Returns the original result when non-null, otherwise an extra overlapping part (if any).
///
/// # Safety
/// Must be called from the game thread with a live moved Body pointer.
pub(crate) unsafe extern "C" fn check_extended_overlap(
    body: *mut u8,
    original: *mut u8,
) -> *mut u8 {
    if !original.is_null() || body.is_null() {
        return original;
    }
    // SAFETY: global set by the editor entry/exit code (0x1403ef368).
    let in_editor = unsafe { *((IS_IN_EDITOR as *const u8).cast::<u8>()) } != 0;
    if !in_editor {
        return ptr::null_mut();
    }
    let this_layer = unsafe { read_u32(body, LAYER) };
    // SAFETY: body is the live moved body.
    let found = unsafe { find_extra_overlap(body) as *mut u8 };
    if this_layer & 0x6 != 0 && !found.is_null() {
        log_once(format_args!(
            "hf_no_squeeze: REJECT this={body:p} l={this_layer} found={found:p}"
        ));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_gains_the_module_layer() {
        assert_eq!(effective_layer(4), 6);
        assert_eq!(effective_layer(2), 2);
        assert_eq!(effective_layer(1), 1);
        assert_eq!(effective_layer(6), 6);
        assert_eq!(effective_layer(7), 7);
        assert_eq!(effective_layer(4095), 4095);
    }

    #[test]
    fn engine_vs_internal_module_is_the_extra_collision() {
        assert!(is_extra_collision(4, 2));
        assert!(is_extra_collision(2, 4));
    }

    #[test]
    fn existing_layer_collisions_are_not_extra() {
        // Already handled by the vanilla layer test.
        assert!(!is_extra_collision(4, 4));
        assert!(!is_extra_collision(4, 6));
        assert!(!is_extra_collision(6, 2));
        assert!(!is_extra_collision(7, 2));
        assert!(!is_extra_collision(4095, 2));
        // Engine still must not collide with the hull layer.
        assert!(!is_extra_collision(4, 1));
        assert!(!is_extra_collision(6, 1));
    }

    #[test]
    fn overlapping_polygons_are_detected() {
        let a = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        let b = [(0.5, 0.5), (2.5, 0.5), (2.5, 2.5), (0.5, 2.5)];
        let c = [(5.0, 5.0), (6.0, 5.0), (6.0, 6.0), (5.0, 6.0)];
        assert!(polygons_overlap(&a, &b));
        assert!(!polygons_overlap(&a, &c));
    }

    #[test]
    fn engine_box_allows_adjacent_block_but_rejects_overlap() {
        const H: f32 = ENGINE_BOX_HALF;
        let engine_box = [(-H, -H), (H, -H), (H, H), (-H, H)];
        let g = 2.857_f32;
        let adjacent_generator = [
            (-g, 7.142 - g),
            (g, 7.142 - g),
            (g, 7.142 + g),
            (-g, 7.142 + g),
        ];
        let overlapping_generator = [
            (-g, 3.571 - g),
            (g, 3.571 - g),
            (g, 3.571 + g),
            (-g, 3.571 + g),
        ];
        assert!(!polygons_overlap(&engine_box, &adjacent_generator));
        assert!(polygons_overlap(&engine_box, &overlapping_generator));
    }

    #[test]
    fn engine_and_module_layers() {
        assert!(engine_like(4));
        assert!(module_like(2));
        assert!(!engine_like(6));
        assert!(!module_like(6));
        assert!(!engine_like(1));
    }
}
