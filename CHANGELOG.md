# Changelog

## v0.1.0 - 2026-12-30

- First release.
- Editor placement checks now treat gimballed engines (layer 4) as colliding with internal modules (layer 2), closing the squeezed-engine exploit.
- Engine-versus-module checks use a synthetic 2x2 engine footprint box, so a generator in the adjacent 2x2 block is allowed while an overlapping module is still rejected.
- Gates the final editor attach click against the same overlap check, blocking prebuilt overlapping assemblies too.
- DEL-key deletion of selected parts now mirrors regular LMB de-mounting: joint-mounted occupants are detached and fuel/ammo containers occupying the deleted part's slots drop loose into the world instead of staying attached with a dangling slot, closing the Shift+LMB select then DEL squeeze.
- Leaves `Body_IsMountedOrPaired` untouched, so multi-joint layouts keep working; battle physics, meshes and collision layers are unchanged.
- 11 tests; `cargo fmt --check` clean.
- Steam 1.163 only.
- Release DLL `hf_no_squeeze.dll` (232448 B) sha256 `D7350FDD92FB31F0BD387D110EAF59BCC49A1D1B84F4F911976DC8B412FD9D96`.
- Release archive `hf-no-squeeze-v0.1.0.zip` (112347 B) sha256 `C7E0611FA8A01199E3D96FEC9995EFAB5A18ADE1B4111B1453DBF79B534D0AD6`.
