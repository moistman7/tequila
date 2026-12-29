# What LarpSandwich Native has, and what of it is here

LarpSandwich Native (v0.1.7-beta) grew from the same base as `native/`. Its history since the common commit 2d4b992 was read for what it fixed or
improved. Nothing of it was built or run. "Checked" below means tests here, on one NVIDIA card; what needs the game says so.

| What | Theirs | Here | Why |
| --- | --- | --- | --- |
| Pipelines a drive needs, compiled ahead | 8f9599c, `often.bin` | taken as an idea, with a list of our own | `src/often.bin` comes from the caches of our own runs (3,808 names); all compute programs go first, and "Play now" waits for them |
| Fading things drawn solid while their pipeline is missing | 8f9599c | not wanted | it changes the picture; the forms that fade are compiled ahead instead |
| The driver's compile threads on the last core | 4395539 | opt-in | `LARP_DRIVER_THREADS=1` restores pinning. By default they stay on the E-cores of an Intel hybrid, and Windows schedules them elsewhere; `0`: always Windows. |
| Compiling on half of the processor before play | d4fa0a1 | already better here | all threads but one while the player waits, few beside play |
| Even steps between generated pictures | 78d455d, 7294279, `later.rs` | taken and changed | `generate.rs`, `Pace`; `LARP_FRAME_GENERATION_EVEN=0` for the way before |
| Holding ticks for less input lag | `hold.rs` | already better here | `tickhold.rs` |
| XeSS frame generation | eee796e | taken and changed | `render/xefg.rs`: switched while the game runs, for HDR too; a film does not remake the window's buffers |
| FSR frame generation | none | none | nothing to take; the menu says that it is not here |
| Cards without Resizable BAR, Windows 10 | 174febc, bddf025 | taken in part | `LARP_PC_RENDER_SHARED=1`; memory by NVAPI stays a choice, and falls back. Not checked on such a card |
| Views refused with 0x80070057 | 78d455d | already here | `views.rs` |
| "Low address" fix | ea5444d | not taken | not in the program: their launcher changes Windows' exploit protection for it, which is the player's to decide |
| Ultrawide and 16:10, pause map | 165078c, 7294279 | taken, with Tequila's options | `engine/wide.rs`; every patch is compared with the program first |
| HDR with RenoDX tone mapping | 165078c | not taken | another picture; HDR here is Tequila's |
| Night windows | 9eb1bb0 | not wanted | another picture, and classic has nothing like it |
| Black 16x16 blocks in shadows | 513e6b7, 78d455d | already here | `TILED_SHADOW_PAIRS`, shared with classic |
| Water black in squares after ray reconstruction went off | 8f9599c | open | concerns `engine/reflections.rs::apart`, for whoever makes reflections full size: the lists that were made one have to be two again |
| Ray reconstruction, neural rendering | db3a2c0, 546d4b8, b6d1064 | own work | `rr.rs`, `neural.rs` |
| Sharpening | ea5444d, b6d1064 | already here | `render/sharpen.rs` |
| A list lent to a draw, words of a table reusing their room | b97290e | open | saves a count up and down and a small allocation a draw; `recorder.rs`; not measured |
| `LARP_GAME_PRIORITY=high` | b6d1064 | not taken | may take time from the driver and other programs; no gain measured |
| Menyoo, TrueKeys | 4c8c8c1 | not taken | a feature of its own, not a fix |
| Sampling of looks, feature profile | 0c3390b, b97290e, 999e2c8 | not wanted | tools for its makers |
