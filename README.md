# hf_no_squeeze

Blocks the "squeezed engine" editor exploits in HighFleet Steam 1.163.

## Using

Put `hf_no_squeeze.dll` in `Modloader/mods`.
The release archive contains it.

## What it does (LLM-written)

- Makes gimballed engines collide with internal modules (fuel, ammo, generator, quarters) during editor placement checks.
- Engine-versus-module checks use a synthetic 2x2 engine footprint box, so a generator in the adjacent 2x2 block is allowed while a module overlapping the engine's 2x2 footprint is rejected.
- Also gates the final editor attach click against the same overlap check, so a prebuilt overlapping assembly cannot be placed either.
- Closes both the Shift+LMB squeeze (two stacked fermas carrying spanning fuel modules) and the triangular-ferma 3x2 squeeze (`MDL_FERMA2X2_04` / `MDL_HARD2X2_04` with a generator and a gimballed engine on their `0x7d3` mounts).
- Makes DEL-key deletion of selected parts follow regular LMB de-mounting: joint-mounted occupants are detached and fuel/ammo containers occupying the deleted part's slots drop loose into the world instead of staying attached with a dangling slot.
- Leaves `Body_IsMountedOrPaired` untouched, so multi-joint layouts with several joint slots on one hull block keep working.
- Battle physics, meshes and collision layers are unchanged.

## What it does (human-written)

- gimbal engines now have a 2x2 box around them, that checks for other medium modules. squeezing two 2x2 modules (generator and gimbal-engine) into a 2x3 space via triangles is now impossible.
- guns are probably affected by this, but nothing actually changes, since guns weren't victims of squeezing in the first place.
- i think slots bigger than that are screwed, but who cares? vanilla doesn't have squeezing problems with large hulls lmao.
- did you know that if you mount a module on 2 separate blocks, then shift+LMB -> DEL one of them, the module is still considered attached? no? good. well regardless, that's fixed.

## Limitations

- Steam 1.163 only; 1.151 addresses are not included.
- Saved designs that already contain an overlap still load; only new editor placements, attaches and DEL-key deletions are handled.

## Building

```text
cargo test
cargo build --release
```

The build produces `target/release/hf_no_squeeze.dll`.

## License

MIT.
See `LICENSE`.
