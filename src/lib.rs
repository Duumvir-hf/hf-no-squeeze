//! HighFleet (1.163) editor: make gimballed engines collide with internal modules.
//!
//! The editor rejects a placement when any moved body overlaps an existing body whose collision
//! layer mask intersects the moved body's (`Body_FindNearestPartInRange 0x14004a560`, called from
//! `Editor_MergeBodiesAtCursor 0x1400c1a16`). Gimballed engines use `m_layer = 4` and internal
//! modules (fuel, ammo, generator, quarters) use `m_layer = 2`, so the check never sees their
//! overlap. This mod wraps the editor call site and, when the vanilla check returns nothing, runs
//! the same geometric polygon test with the effective layer `layer | ((layer & 4) >> 1)`.
//!
//! `Body_IsMountedOrPaired` is not touched, so multi-joint's several joint slots per block keep
//! working unchanged.

highfleet_mod_api::export_logger!();

mod delete;
mod mem;
mod patches;
mod squeeze;

use std::ffi::c_char;

use patchy::{PatchSession, ProcessModule};

const IMAGE_BASE: usize = 0x1_4000_0000;
const _: () = assert!(IMAGE_BASE == 0x140000000);

#[no_mangle]
unsafe extern "C" fn version(_version: *const c_char) -> bool {
    true
}

fn install(session: &mut PatchSession, module: ProcessModule) -> Result<usize, String> {
    let target = &patches::TARGET_1163;
    let site = module
        .resolve_rva(target.call_site)
        .map_err(|error| format!("{:#x}: {error}", target.call_site))?;

    for attempt in 0..=20 {
        if mem::readable(site, target.vanilla.len()) {
            // SAFETY: readable for the length just checked.
            let bytes = unsafe { mem::bytes(site, target.vanilla.len()) };
            if bytes == target.vanilla {
                break;
            }
            if attempt == 20 {
                return Err(format!(
                    "{site:#x}: bytes {bytes:02x?} differ from the recorded 1.163 call; squeeze fix \
                     skipped"
                ));
            }
        }
        if attempt == 20 {
            return Err(format!("{site:#x}: not readable; squeeze fix skipped"));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    let resume = site + target.vanilla.len();
    let mut trampoline = patchy::Trampoline::new();
    // Save the moved-body pointer OUTSIDE the 32-byte shadow space: the called function
    // spills its own argument/point into [rsp..rsp+0x20). `sub 0x30` keeps RSP 16-byte aligned.
    trampoline.bytes(&[0x48, 0x83, 0xec, 0x30]); // sub rsp, 0x30
    trampoline.bytes(&[0x48, 0x89, 0x4c, 0x24, 0x20]); // mov [rsp + 0x20], rcx
                                                       // Original: call qword ptr [rax + 0x1b0] (rcx = moved body, edx = 1, r8b = 1).
    trampoline.bytes(&[0xff, 0x90, 0xb0, 0x01, 0x00, 0x00]);
    trampoline.bytes(&[0x48, 0x89, 0xc2]); // mov rdx, rax (vanilla result)
    trampoline.bytes(&[0x48, 0x8b, 0x4c, 0x24, 0x20]); // mov rcx, [rsp + 0x20] (body)
    trampoline.absolute_call(squeeze::check_extended_overlap as *const ());
    trampoline.bytes(&[0x48, 0x83, 0xc4, 0x30]); // add rsp, 0x30
    trampoline.relative_jump(resume);

    // SAFETY: the six bytes were verified to be the recorded call instruction; the trampoline
    // replaces that call, emulates it, runs the extra check and jumps back to `resume`.
    unsafe { session.detour_trampoline(site, target.vanilla.len(), trampoline) }
        .map_err(|error| format!("{site:#x}: {error}"))?;

    log::info!(
        "hf_no_squeeze: {site:#x} — gimballed engines now overlap-check against layer-2 internal \
         modules in the editor"
    );

    // Also gate the attach itself: Editor_MouseButtonHandler's call to Editor_AttachPartToBody.
    // Even if a merge path slipped past, refuse the click when any held body overlaps a scene
    // engine/module body.
    let attach_site = module
        .resolve_rva(target.attach_call_site)
        .map_err(|error| format!("{:#x}: {error}", target.attach_call_site))?;
    let attach_function = module
        .resolve_rva(target.attach_function)
        .map_err(|error| format!("{:#x}: {error}", target.attach_function))?;
    if !mem::readable(attach_site, target.attach_vanilla.len()) {
        return Err(format!(
            "{attach_site:#x}: not readable; attach gate skipped"
        ));
    }
    // SAFETY: readable for the length just checked.
    let attach_bytes = unsafe { mem::bytes(attach_site, target.attach_vanilla.len()) };
    if attach_bytes != target.attach_vanilla {
        return Err(format!(
            "{attach_site:#x}: bytes {attach_bytes:02x?} differ from the recorded 1.163 call; \
             attach gate skipped"
        ));
    }

    let mut gate = patchy::Trampoline::new();
    gate.bytes(&[0x48, 0x83, 0xec, 0x20]); // shadow space, RSP stays 16-aligned
    gate.absolute_call(squeeze::attach_gate as *const ());
    gate.bytes(&[0x84, 0xc0]); // test al, al
    let reject = gate.new_label();
    gate.jump_if(patchy::Condition::Equal, reject);
    gate.absolute_call(attach_function as *const ());
    gate.bytes(&[0x48, 0x83, 0xc4, 0x20]); // add rsp, 0x20
    gate.relative_jump(attach_site + target.attach_vanilla.len());
    gate.bind(reject)
        .map_err(|error| format!("attach gate label: {error}"))?;
    gate.bytes(&[0x31, 0xc0]); // xor eax, eax (false)
    gate.bytes(&[0x48, 0x83, 0xc4, 0x20]); // add rsp, 0x20
    gate.relative_jump(attach_site + target.attach_vanilla.len());

    // SAFETY: bytes verified; trampoline gates the original call.
    unsafe { session.detour_trampoline(attach_site, target.attach_vanilla.len(), gate) }
        .map_err(|error| format!("{attach_site:#x}: {error}"))?;
    log::info!("hf_no_squeeze: {attach_site:#x} — attach gate installed");

    // DEL-key deletion: before Editor_DeleteAllParts kills the selected bodies, detach mounted
    // joint/container occupants exactly like Body_PickUpForDrag's LMB de-mount path.
    let delete_site = module
        .resolve_rva(target.delete_call_site)
        .map_err(|error| format!("{:#x}: {error}", target.delete_call_site))?;
    let delete_function = module
        .resolve_rva(target.delete_function)
        .map_err(|error| format!("{:#x}: {error}", target.delete_function))?;
    if !mem::readable(delete_site, target.delete_vanilla.len()) {
        return Err(format!(
            "{delete_site:#x}: not readable; delete cleanup skipped"
        ));
    }
    // SAFETY: readable for the length just checked.
    let delete_bytes = unsafe { mem::bytes(delete_site, target.delete_vanilla.len()) };
    if delete_bytes != target.delete_vanilla {
        return Err(format!(
            "{delete_site:#x}: bytes {delete_bytes:02x?} differ from the recorded 1.163 \
             Editor_DeleteAllParts call; delete cleanup skipped"
        ));
    }

    let mut cleanup = patchy::Trampoline::new();
    cleanup.bytes(&[0x48, 0x83, 0xec, 0x20]); // shadow space, RSP stays 16-aligned
    cleanup.absolute_call(delete::cleanup_selected_delete as *const ());
    cleanup.absolute_call(delete_function as *const ());
    cleanup.bytes(&[0x48, 0x83, 0xc4, 0x20]); // add rsp, 0x20
    cleanup.relative_jump(delete_site + target.delete_vanilla.len());

    // SAFETY: bytes verified; trampoline runs the selection cleanup and then the original call.
    unsafe { session.detour_trampoline(delete_site, target.delete_vanilla.len(), cleanup) }
        .map_err(|error| format!("{delete_site:#x}: {error}"))?;
    log::info!(
        "hf_no_squeeze: {delete_site:#x} — DEL selection cleanup installed \
         (before Editor_DeleteAllParts)"
    );
    Ok(site)
}

#[no_mangle]
unsafe extern "C" fn init() -> bool {
    let module = match ProcessModule::main() {
        Ok(module) => module,
        Err(error) => {
            log::error!("hf_no_squeeze: cannot find the game module: {error}");
            return false;
        }
    };

    let mut session = PatchSession::new();
    match install(&mut session, module) {
        Ok(_) => {
            if let Err(error) = session.install_permanently() {
                log::error!("hf_no_squeeze: the patch could not be installed: {error}");
                return false;
            }
            true
        }
        Err(error) => {
            log::error!("hf_no_squeeze: {error}");
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_base_is_the_one_the_addresses_use() {
        assert_eq!(IMAGE_BASE, 0x140000000);
    }

    #[test]
    fn the_call_site_is_the_recorded_indirect_call() {
        assert_eq!(patches::TARGET_1163.vanilla.len(), 6);
        assert_eq!(
            patches::TARGET_1163.vanilla,
            [0xff, 0x90, 0xb0, 0x01, 0x00, 0x00]
        );
    }

    #[test]
    fn the_delete_call_site_is_the_recorded_escape_key_call() {
        assert_eq!(patches::TARGET_1163.delete_vanilla.len(), 5);
        assert_eq!(
            patches::TARGET_1163.delete_vanilla,
            [0xe8, 0xd1, 0x0a, 0xf5, 0xff]
        );
        assert_eq!(patches::TARGET_1163.delete_function, 0x0daaf0);
    }
}
