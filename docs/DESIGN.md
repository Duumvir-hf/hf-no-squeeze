# hf_no_squeeze internals (1.163)

**Status: v0.1.0 released 2026-12-30, verified in play** (probe12: "works, nice."; probe10:
"damn, nice, works. it still snaps the assembly, but doesn't allow placing it. very good.";
probe11 added the synthetic 2x2 engine footprint box for the layer-2 extra check; probe12 adds the
DEL-key selection cleanup). Full findings are in
`../../hf_notes/docs/findings/ships/editor-engine-squeeze.md`; this page is the short hook summary.

Three hooks:

1. `0x1400c1a16` in `Editor_MergeBodiesAtCursor 0x1400c12a0`: `FF 90 B0 01 00 00`
   (`CALL [RAX+0x1b0]`, `RCX` = moved body, `EDX=R8B=1`). Trampoline emulates the call, then a Rust
   callback extends the check when the vanilla result is null and `IsInEditor` (`0x1403ef368`) is
   set: effective layer `l | ((l & 4) >> 1)`, only pairs whose vanilla layers did not intersect,
   no owner filter, geometry via `Body_ShapeDistance` (vtable `+0x1b8`) or manual world-space mesh
   SAT (`Mesh` at body `+0x1b8`, vertices ptr `+0x48`, count i32 `+0x50`, transform via vtable
   `+0xe8`; fallback required because live editor parts may keep their own `b2b` while the fixture
   lives on the Frame body). Probe11: when the layer-4 part is engine-like (bit 4 set, bit 2 clear)
   and the other is module-like (bit 2 set, bit 4 clear), the check tests the module mesh against
   a synthetic 2x2 engine footprint box (half-extent `3.429`, transformed by engine `+0xe8`)
   instead of the engine's tall 3-block mesh; this allows a generator in the adjacent 2x2 block
   above/below the engine while still rejecting a module sharing its 2x2 footprint.
2. `0x1400bc0f3` in `Editor_MouseButtonHandler 0x1400bbbf0`: `E8 48 4A 00 00`
   (`CALL Editor_AttachPartToBody 0x1400c0b40`). Trampoline calls `attach_gate()`; if it returns
   0 the attach is refused (AX=0) without calling the original. The gate reads the held list
   (count i32 `0x1439e92ac`, body pointers at `0x1439e9408 + 0x18*i`), **expands each held entry's
   `+0x100` children recursively** (on an RMB-selected assembly the held list contains only the
   Frame, `code=0x1f`), then rejects if any held body with layer bit 2/4 overlaps a non-held scene
   body with the complementary layer via the same fixture/mesh test.
3. `0x14018a01a` in `Editor_HandleEscapeKey 0x140189fa0` (VK_DELETE `0x2e` branch):
   `E8 D1 0A F5 FF` (`CALL Editor_DeleteAllParts 0x1400daaf0`). Despite its name,
   `Editor_DeleteAllParts` deletes the editor **selection** roster (`0x1403ef3a0` when
   `0x1403ef370 != 0`, else `0x1403ef3d0`; `CVec<Link>` stride `0x18`, body pointer at link `+8`)
   via `vtable+0x48` without detaching slot occupants. The trampoline first calls
   `delete::cleanup_selected_delete`, then `Editor_DeleteAllParts`, then returns to
   `0x14018a01f`. Cleanup mirrors `Body_PickUpForDrag 0x140185ff0`'s editor de-mount for every
   non-protected, non-GUI selected body whose master is Body-class (`code & 0x0f == 0x0f`):
   first pass over `body+0x350..+0x358` slots detaches occupied joint slots (`m_bind +0x80 & 2`)
   with `Body_DetachFromNode 0x1402dcf30` (+ `Part_RemoveRotorParts 0x14004e870` on slot 0 with a
   non-null `slot+0x70`); second pass over the slots (now with joint occupants cleared) removes
   from master (`vtable+0x68`) and adds to `Level_m_world` (`*0x147fc6f88`, vtable `+0x50`) every
   remaining occupant whose `m_bind & 2` is set or `Part_IsFuelOrAmmoContainer 0x140049d00`
   returns true, unless the occupant is itself selected or its master is no longer Body-class
   (already moved to the world). This drops the fuel/ammo containers out of the Frame as loose
   world parts instead of leaving them with dangling slots when the hull block is killed.
4. Trampoline details: site RSP is 16-aligned before `CALL`; `sub rsp,0x30` and save `rcx` at
   `[rsp+0x20]` (NOT `[rsp]` — the first 0x20 bytes are shadow space and
   `Body_FindNearestPartInRange` writes its center point to entry `RSP+8` == caller `[rsp]`).
   The attach-gate and DEL-cleanup trampolines use `sub rsp,0x20` with `absolute_call` uses
   `FF 15 02 00 00 00 EB 08 <abs64>`.

`Body_IsMountedOrPaired`/`Body_TryAttachBodies`/`parts.seria`/battle layers untouched; multi-joint
compatible. Loaded designs with an existing overlap still load (only editor placement/attach is
gated). 1.151 not done. Probe logging still installed in probe12.

Old test notes (below) kept for history.

Sites (image base `0x140000000`):

- Hook: call at `0x1400c1a16` in `Editor_MergeBodiesAtCursor 0x1400c12a0`,
  bytes `FF 90 B0 01 00 00` (`CALL qword ptr [RAX+0x1b0]`), `RCX` = moved body, `EDX = R8B = 1`.
  Replaced through `patchy::PatchSession::detour_trampoline` with a 6-byte site.
- Trampoline (mid-function, RSP 16-aligned for calls at the site):
  `sub rsp,0x30; mov [rsp+0x20],rcx; call [rax+0x1b0]; mov rdx,rax; mov rcx,[rsp+0x20];
   call <check_extended_overlap>; add rsp,0x30; jmp 0x1400c1a1c`.
  Do NOT keep the saved body at `[rsp]`: the original call's 32-byte shadow space is
  `[rsp..rsp+0x20)` and `Body_FindNearestPartInRange` writes its center point to entry `[rsp+8]`,
  which is `[caller_rsp]` (probe1 crashed from loading that float pair as the body pointer).
- Callback extra scan mirrors `Body_FindNearestPartInRange 0x14004a560` (global body array
  `0x143a33c90`, count u32 `0x143a51150`, cap 15000; Frame children walk at `+0x100`; owner check
  `+0xb8 == 0 || +0xc0 != this+0xc0`; layer `+0x1f0`; state `+0x48 >= 2`; code `+0x28` low nibble).
  Extra condition: `this.layer & cand.layer == 0` and
  `eff(layer) = layer | ((layer & 4) >> 1)` intersects. Geometry via
  `Body_ShapeDistance` (vtable `+0x1b8`, needs `b2f` fixtures, same function the vanilla scan
  calls). Only active when `IsInEditor` (`0x1403ef368`) is non-zero.

Vanilla layer values (`163 Highfleet/Libraries/parts.seria`): FERMA/HARD omit `m_layer` ->
`Body_InitDefaultFields 0x1400496e2` sets `1`; fuel/ammo/generator/quarters `2`; MDL_ENGINE_01/03/
04/041 `4`; cannons `6`; legs `7`; MDL_ARMOR2X1_01 `4095`.

`MDL_FERMA2X2_04` / `MDL_HARD2X2_04`: triangular mesh (`(3.43,-3.43),(3.43,3.43),(-3.43,3.43)`)
but full 2x2 slot grid: four `m_type=1609` cells + one `m_type=2003` at `(0,0)` on the hypotenuse;
border `m_type=5` slots only on the two legs. Two such triangles with bounding boxes offset by one
cell (`3.571`) have disjoint meshes, so the ferma-ferma overlap check passes; their `0x7d3`
mounts sit one cell apart and each can take a medium module (generator 0x251 / ammo 0x451 / gimbal
engine 0x92). `shitter.seria` is exactly this: triangle at `(-3.571,10.714)` angle pi with
`MDL_GENERATOR_01` bound `0x7d3<->0x251`, triangle at `(0,10.714)` angle 0 with `MDL_ENGINE_04`
loose body bound `0x7d3<->0x92`.

Known limit: saved designs that already contain the overlap (like `shitter.seria`) still load; the
hook only rejects new editor placements/moves. 1.151 addresses not added yet.
