//! 1.163 editor placement-check address.
//!
//! `Editor_MergeBodiesAtCursor 0x1400c12a0`, inside the loop that rejects a moved body
//! (`plVar18`) when `vtable+0x1b0` finds a nearby part:
//!
//! ```text
//! 1400c1a0c  MOV RAX,[RCX]           ; vtable
//! 1400c1a0f  MOV R8B,1
//! 1400c1a12  MOVZX EDX,R8B
//! 1400c1a16  CALL qword ptr [RAX+0x1b0]   ; Body_FindNearestPartInRange(body, 1, 1)
//! ```

pub(crate) struct Target {
    /// RVA of the six-byte indirect call to patch.
    pub call_site: usize,
    /// Vanilla bytes that must be present before patching.
    pub vanilla: &'static [u8],
    /// RVA of the `Editor_AttachPartToBody` call inside `Editor_MouseButtonHandler`.
    pub attach_call_site: usize,
    /// Vanilla bytes of that five-byte direct call.
    pub attach_vanilla: &'static [u8],
    /// RVA of `Editor_AttachPartToBody` itself.
    pub attach_function: usize,
    /// RVA of the `Editor_DeleteAllParts` call inside `Editor_HandleEscapeKey` (VK_DELETE branch).
    pub delete_call_site: usize,
    /// Vanilla bytes of that five-byte direct call.
    pub delete_vanilla: &'static [u8],
    /// RVA of `Editor_DeleteAllParts` itself.
    pub delete_function: usize,
}

pub(crate) const TARGET_1163: Target = Target {
    call_site: 0x0c1a16,
    vanilla: &[0xff, 0x90, 0xb0, 0x01, 0x00, 0x00],
    attach_call_site: 0x0bc0f3,
    attach_vanilla: &[0xe8, 0x48, 0x4a, 0x00, 0x00],
    attach_function: 0x0c0b40,
    delete_call_site: 0x18a01a,
    delete_vanilla: &[0xe8, 0xd1, 0x0a, 0xf5, 0xff],
    delete_function: 0x0daaf0,
};
