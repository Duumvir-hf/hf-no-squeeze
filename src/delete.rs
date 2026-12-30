//! DEL-key deletion cleanup in the editor.
//!
//! `Editor_HandleEscapeKey 0x140189fa0` runs `Editor_DeleteAllParts 0x1400daaf0` (despite the
//! name, it deletes the editor *selection* list) when VK_DELETE (`0x2e`) is released. That
//! routine kills every selected body through `vtable+0x48` without detaching the occupants of
//! their slots, so a fuel/ammo container spanning the deleted hull block and a surviving hull
//! block stays attached with a dangling slot (the triangular-ferma/engine squeeze exploit).
//!
//! Regular LMB de-mounting (`Body_PickUpForDrag 0x140185ff0`) avoids this: it first detaches
//! every occupied joint slot (`m_bind & 2`) through `Body_DetachFromNode`, then removes from
//! master and re-adds to the world every remaining occupant whose `m_bind & 2` is set or which
//! `Part_IsFuelOrAmmoContainer` classifies as a container. This module mirrors that cleanup on
//! the selection before the vanilla delete loop runs.
//!
//! The hook wraps the five-byte `CALL Editor_DeleteAllParts` at `0x14018a01a` inside
//! `Editor_HandleEscapeKey`.

use std::ptr;

const IS_IN_EDITOR: usize = 0x1403ef368;
const ROSTER_MODE: usize = 0x1403ef370;
const ROSTER_A: usize = 0x1403ef3a0;
const ROSTER_B: usize = 0x1403ef3d0;
const LEVEL_WORLD_PTR: usize = 0x147fc6f88;

const LINK_STRIDE: usize = 0x18;
const LINK_NODE: usize = 0x08;
const MAX_SELECTED: usize = 4096;

const BODY_CODE: usize = 0x28;
const BODY_MASTER: usize = 0x88;
const BODY_SLOTS_BEGIN: usize = 0x350;
const BODY_SLOTS_END: usize = 0x358;
const CODE_BODY_MASK: u8 = 0x0f;
const CODE_GUI_PATTERN: u32 = 0x4000f;
const PROTECTED_PART_FLAG: u32 = 0x40;

const SLOT_OCCUPANT: usize = 0x58;
const SLOT_MASTER: usize = 0x70;
const SLOT_BIND: usize = 0x80;
const SLOT_M_BIND_JOINT: u32 = 0x2;

const REMOVE_FROM_MASTER_SLOT: usize = 0x68;
const WORLD_ADD_SLOT: usize = 0x50;

const CHECK_SHIP_PART_FLAG_ACTIVE: usize = 0x140049470;
const PART_IS_FUEL_OR_AMMO_CONTAINER: usize = 0x140049d00;
const BODY_DETACH_FROM_NODE: usize = 0x1402dcf30;
const PART_REMOVE_ROTOR_PARTS: usize = 0x14004e870;

static CLEANUP_LOG_BUDGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// True when regular LMB pickup detaches this occupant from its master and drops it to the world.
pub(crate) fn needs_world_detach(bind: u32, is_container: bool) -> bool {
    bind & SLOT_M_BIND_JOINT != 0 || is_container
}

/// True when a code byte belongs to a Body-derived class (Body, Frame, Creature).
pub(crate) fn is_body_class_code(code: u8) -> bool {
    code & CODE_BODY_MASK == CODE_BODY_MASK
}

unsafe fn read_u8(address: *const u8, offset: usize) -> u8 {
    // SAFETY: caller guarantees the object is live and the field is inside it.
    unsafe { *address.add(offset) }
}

unsafe fn read_u32(address: *const u8, offset: usize) -> u32 {
    // SAFETY: unaligned read avoids assuming field alignment.
    unsafe { ptr::read_unaligned(address.add(offset).cast::<u32>()) }
}

unsafe fn read_usize(address: *const u8, offset: usize) -> usize {
    // SAFETY: unaligned read avoids assuming field alignment.
    unsafe { ptr::read_unaligned(address.add(offset).cast::<usize>()) }
}

unsafe fn body_class_code(body: *const u8) -> u8 {
    // SAFETY: body is a live Body-derived node.
    unsafe { read_u8(body, BODY_CODE) }
}

unsafe fn master_is_body(body: *const u8) -> bool {
    // SAFETY: body is live; master may be null.
    let master = unsafe { read_usize(body, BODY_MASTER) } as *const u8;
    !master.is_null() && is_body_class_code(unsafe { body_class_code(master) })
}

unsafe fn selected_contains(roster_begin: usize, count: usize, needle: usize) -> bool {
    if needle == 0 {
        return false;
    }
    for index in 0..count {
        // SAFETY: roster entries are Link records; the body pointer is at +8 (Link.node).
        let entry =
            unsafe { read_usize((roster_begin + index * LINK_STRIDE) as *const u8, LINK_NODE) };
        if entry == needle {
            return true;
        }
    }
    false
}

unsafe fn detach_from_master(part: *mut u8) {
    // SAFETY: part is a live Body-derived node.
    let vtable = unsafe { read_usize(part, 0) };
    if vtable == 0 {
        return;
    }
    // SAFETY: vtable slot +0x68 is Body's remove-from-master virtual.
    let target = unsafe { read_usize(vtable as *const u8, REMOVE_FROM_MASTER_SLOT) };
    if target == 0 {
        return;
    }
    // SAFETY: Windows x64 free-function convention matches the game's member call ABI.
    let remove: extern "C" fn(*mut u8) -> u8 = unsafe { std::mem::transmute(target) };
    let _ = remove(part);
}

unsafe fn add_to_world(part: *mut u8) -> bool {
    // SAFETY: Level_m_world pointer global set by the level loader.
    let world = unsafe { std::ptr::read_unaligned(LEVEL_WORLD_PTR as *const usize) };
    if world == 0 {
        return false;
    }
    // SAFETY: world is a live Node with a vtable.
    let vtable = unsafe { std::ptr::read_unaligned(world as *const usize) };
    if vtable == 0 {
        return false;
    }
    // SAFETY: Level/node vtable +0x50 is add-child (Body::Add-style reparenting to the world).
    let target = unsafe {
        std::ptr::read_unaligned((vtable as *const u8).add(WORLD_ADD_SLOT).cast::<usize>())
    };
    if target == 0 {
        return false;
    }
    // SAFETY: same convention as Level_m_world->vtable+0x50(world, part, 0, 0) in pickup.
    let add: extern "C" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(target) };
    add(world, part as usize, 0, 0);
    true
}

unsafe fn part_is_fuel_or_ammo_container(part: *const u8) -> bool {
    // SAFETY: live Body pointer; vanilla checks Stats category / MDL_FUEL_01 oid.
    let classify: extern "C" fn(*const u8) -> u8 =
        unsafe { std::mem::transmute(PART_IS_FUEL_OR_AMMO_CONTAINER) };
    classify(part) != 0
}

unsafe fn is_protected(body: *const u8) -> bool {
    // SAFETY: live Body pointer; vanilla part-flag check.
    let check: extern "C" fn(*const u8, u32) -> u8 =
        unsafe { std::mem::transmute(CHECK_SHIP_PART_FLAG_ACTIVE) };
    check(body, PROTECTED_PART_FLAG) != 0
}

unsafe fn is_gui_code(body: *const u8) -> bool {
    // SAFETY: live Body pointer; mirrors Editor_DeleteAllParts' GUI branch test.
    (unsafe { read_u32(body, BODY_CODE) } & CODE_GUI_PATTERN) == CODE_GUI_PATTERN
}

/// Runs before `Editor_DeleteAllParts`: for every body that will be killed, detach its
/// joint-mounted occupants and drop fuel/ammo containers (and any remaining `m_bind & 2`
/// occupants) out of the master Frame into the world, exactly like `Body_PickUpForDrag`.
///
/// # Safety
/// Must run on the game thread from the editor key handler with live editor state.
pub(crate) unsafe extern "C" fn cleanup_selected_delete() {
    // SAFETY: global set by editor entry/exit.
    if unsafe { std::ptr::read_unaligned(IS_IN_EDITOR as *const u8) } == 0 {
        return;
    }
    // SAFETY: editor mode byte selects the active selection roster.
    let roster = if unsafe { std::ptr::read_unaligned(ROSTER_MODE as *const u8) } != 0 {
        ROSTER_A
    } else {
        ROSTER_B
    };
    // SAFETY: roster is a CVec<Link>: begin at +0, end at +8, stride 0x18.
    let begin = unsafe { std::ptr::read_unaligned(roster as *const usize) };
    let end = unsafe { std::ptr::read_unaligned((roster + 8) as *const usize) };
    if begin == 0 || end <= begin {
        return;
    }
    let count = ((end - begin) / LINK_STRIDE).min(MAX_SELECTED);
    if count == 0 {
        return;
    }
    let log_index = CLEANUP_LOG_BUDGET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if log_index < 40 {
        log::info!("hf_no_squeeze: DEL cleanup selection count={count}");
    }

    for index in 0..count {
        // SAFETY: roster entries are live Link records; body pointer at +8.
        let body_raw = unsafe { read_usize((begin + index * LINK_STRIDE) as *const u8, LINK_NODE) };
        if body_raw == 0 {
            continue;
        }
        let body = body_raw as *const u8;
        // SAFETY: selected nodes are Body-derived; skip protected and GUI entries exactly like
        // Editor_DeleteAllParts does before its kill dispatch.
        if !is_body_class_code(unsafe { body_class_code(body) }) {
            continue;
        }
        if unsafe { is_protected(body) } || unsafe { is_gui_code(body) } {
            continue;
        }
        if index > 0 && unsafe { selected_contains(begin, index, body_raw) } {
            continue;
        }

        // SAFETY: Body slot vector at +0x350..+0x358 holds Slot* entries.
        let slots_begin = unsafe { read_usize(body, BODY_SLOTS_BEGIN) };
        let slots_end = unsafe { read_usize(body, BODY_SLOTS_END) };
        if slots_begin == 0 || slots_end <= slots_begin {
            continue;
        }
        let slot_count = ((slots_end - slots_begin) / 8).min(4096);
        if slot_count == 0 {
            continue;
        }

        // First pass (same as pickup): detach occupied joint slots and remove rotor parts for
        // slot index 0. Body_DetachFromNode clears the occupant link and queued joints.
        for slot_index in 0..slot_count {
            // SAFETY: slot vector holds live Slot pointers.
            let slot =
                unsafe { read_usize((slots_begin + slot_index * 8) as *const u8, 0) } as *const u8;
            if slot.is_null() {
                continue;
            }
            // SAFETY: live Slot record; m_block.node at +0x58, m_bind at +0x80.
            let occupant = unsafe { read_usize(slot, SLOT_OCCUPANT) };
            if occupant == 0 {
                continue;
            }
            let bind = unsafe { read_u32(slot, SLOT_BIND) };
            if bind & SLOT_M_BIND_JOINT == 0 {
                continue;
            }
            let detach: extern "C" fn(*mut u8) -> u8 =
                unsafe { std::mem::transmute(BODY_DETACH_FROM_NODE) };
            // SAFETY: slot is the owning body's live Slot record.
            let _ = detach(slot as *mut u8);
            if slot_index == 0 {
                // SAFETY: slot.m_master.node is the owning body (or null).
                let slot_master = unsafe { read_usize(slot, SLOT_MASTER) };
                if slot_master != 0 {
                    let remove_rotors: extern "C" fn(*mut u8) =
                        unsafe { std::mem::transmute(PART_REMOVE_ROTOR_PARTS) };
                    // SAFETY: live node owning the slot.
                    remove_rotors(slot_master as *mut u8);
                }
            }
        }

        // Second pass (editor branch of pickup): only runs when the picked body's master is a
        // Body-derived node (the ship Frame qualifies; a loose world body does not).
        if !(unsafe { master_is_body(body) }) {
            continue;
        }
        for slot_index in 0..slot_count {
            // SAFETY: slot vector holds live Slot pointers.
            let slot =
                unsafe { read_usize((slots_begin + slot_index * 8) as *const u8, 0) } as *const u8;
            if slot.is_null() {
                continue;
            }
            // SAFETY: live Slot; m_block.node at +0x58, m_bind at +0x80.
            let occupant = unsafe { read_usize(slot, SLOT_OCCUPANT) };
            if occupant == 0 {
                continue;
            }
            let occupant_ptr = occupant as *const u8;
            if !is_body_class_code(unsafe { body_class_code(occupant_ptr) }) {
                continue;
            }
            let bind = unsafe { read_u32(slot, SLOT_BIND) };
            let is_container = unsafe { part_is_fuel_or_ammo_container(occupant_ptr) };
            if !needs_world_detach(bind, is_container) {
                continue;
            }
            // Occupants that are themselves selected will be killed by the vanilla loop.
            if unsafe { selected_contains(begin, count, occupant) } {
                continue;
            }
            // Skip anything no longer mounted on a Body-derived master (for example a container
            // already detached from an earlier selected body in this same pass).
            if !(unsafe { master_is_body(occupant_ptr) }) {
                continue;
            }
            unsafe { detach_from_master(occupant as *mut u8) };
            let added = unsafe { add_to_world(occupant as *mut u8) };
            if log_index < 200 {
                log::info!(
                    "hf_no_squeeze: DEL detach occupant={occupant:#x} from={body_raw:#x} \
                     slot={slot_index} bind={bind:#x} container={is_container} world_add={added}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joint_and_container_occupants_are_detached() {
        assert!(needs_world_detach(0x92, false));
        assert!(needs_world_detach(0x449, true));
        assert!(!needs_world_detach(0x449, false));
        assert!(!needs_world_detach(0, false));
    }

    #[test]
    fn body_class_code_matches_body_low_nibble() {
        assert!(is_body_class_code(0x0f));
        assert!(is_body_class_code(0x1f));
        assert!(is_body_class_code(0x4f));
        assert!(!is_body_class_code(0x07));
        assert!(!is_body_class_code(0x00));
    }
}
