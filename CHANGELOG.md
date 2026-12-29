# Changelog — Tequila

## v0.8.2 (2026-12-29) — Mod Manager V2, XeSS/XeMFG, Debug Tab, Faster Startup, Controller Prompts & Stability

- **Shader compatibility:** `render.pack` from v0.8.0 / v0.8.1 stays compatible. Updated shader programs and `often.bin` pipelines compile automatically on first start.

### Launcher, Mods & UI
- **Mod Manager V2:** install, update, toggle, and remove mods as packages (including multi-ZIP installs), organize sets with Collections, undo updates/removals, and roll back interrupted changes (by albiiced). Paginated mod sources now crawl all pages and eagerly resolve card thumbnails (#102).
- **One-click VISE 1.2.0 switch (#147):** the pinned VISE 1.2.0 runner (by letilav0) appears as an off-by-default switch under **Mods → Installed**; turning it on downloads and installs the SHA-256-verified archive into the right Classic and Native folders (with private payload, stream/texture deployment, DGTX texture streaming, Story save forwarding, and fixed toggle handling). Nothing is downloaded, installed, or loaded while off.
- **Liquid Glass UI alignment:** harmonized the v0.8.2 Mod Manager and Debug tab with Tequila's Liquid Glass aesthetic across dark and `paper` light themes.
- **Debug tab (#143):** set `LARP_*` / `TEQUILA_*` variables right in Launcher Settings without a command window, with a searchable list of ~1,689 variables.
- **XeSS / XeMFG & fixes (#152):** opt-in XeSS frame generation (XeMFG with MFG-Unlocker 1.8 and XeSS engine for DLSS INT8), fixing Enhanced Barriers state mismatches on sanitized XeSS inputs, sanitized motion vectors for Frame Generation under XeSS/FSR, `tickhold` 1× V-Sync refresh leak under Intel XeFG, live multiplier pause/reset, `xefgSwapChainGetLastPresentStatus` checks, and launcher `own_int8` INI scoping/save ordering.
- **VIrage v1.0.0 (headless) benchmark runtime:** optional download on the Runtimes page (by Marc Mas); benchmarks settle at noon and record 1% and 0.1% lows. Benchmark Results opens VIrage's actual results folder.
- **New launcher toggles & tools:** **Clear Shader Cache** beside Prepare Shaders (#85), **Ray Tracing** toggle in Settings › Graphics (#144), **Total FPS Cap** (#142, requested by raduagc), configurable **performance overlay hotkey** and persisted Off/Simple/Full mode (#72), **Steady Indirect Light warning** across all languages (#141), **F10 camera switch notice toggle** (#133), **Allow dev updates** (on by default; official `recompdev/tequila` releases always come first), NVIDIA **Developer Mode tip**, **Export Settings** while playing, multi-profile launch prompt & `VodkaPlayers.asi` warning (#92), **VODKA settings & Series S import fixes** (#55, #168), Native/DLAA persistence & F10 save (#101), MFG-Unlocker mismatch logs & crash advice gated on actual load (#214), and Cancel grace period during Prepare Shaders.
- **Translations:** complete **Simplified Chinese** (#213, by Coalmeow) and **Vietnamese** (#119, by ALei2310) translations across the launcher, trophies, and Native.

### Lights, Reflections, Upscaling & Visuals
- **RTX 50 dark sky/cloud/fog blocks fixed:** bounds-checks the cloud shadow sample in `gather_classified` (Ememas07/tequila #9, by jorjanion), alongside early-depth sky/cloud block fixes.
- **AMD RDNA 2 RT shadow fixes:** preserves negative bent-cone tilt on RDNA 2 with RT (`LARP_RDNA2_BENT_CONES=0` reverts) and softens dark shadows during exposure changes (`LARP_RDNA2_NIGHT_SHADOWS=0` reverts), with an **AMD RDNA2 shadow fix** toggle in Launcher Settings → Advanced (by zadyma and Marc Mas).
- **Path Tracing fixes & stratification (#30, #70, #86, #153):** fixes `PtSlots::snapshot` `raw_bias` stride for `R32_UINT` typed uint descriptors (fixing plain index buffers, cutout sun shadows, and 4× oversized bounds), preserves reservoir `age` in `pt_reuse_spatial.hlsl`, adds Full PT stratification to cut shadow/penumbra boiling, stabilizes headlights/contact shadows/rain, settles indirect GI sooner, and logs clear activation blockers.
- **DLSS 5 (`neural_rendering`) Force On (#151) & HDR black-level fix (#89):** adds `Off / On / Force on` across Native, Classic, F1/F10, and Launcher (matching Ray Reconstruction), bypassing pressure/relapse/lockout auto-disables while keeping DLL/hardware/format checks intact, and fixes HDR near-black lifting/clipping.
- **Full-detail reflections & upscale fix (#139):** new option in Settings → Graphics and F10 (off by default, Native & Classic); full-detail reflections below Ultra are no longer enlarged as if half size.
- **Ray Reconstruction, reflections & shadows:** water RR guides and motion (#61), **16× anisotropic filtering** on static samplers (#93), **street-lamp RT structures** and cleared borrowed view flags (#90), **car-bumper shadow trail fix** restricting GI history searches to foliage (#150, from Fidelity `hustler-10`), **Steady Indirect Light probe grain fix** (#104), **parked cars & people steady RT reflections** (`LARP_RT_STEADY_OBJECTS=0` reverts), **broken `2ee026ab4e20bbd5` mesh override disabled by default**, RT-off truly disabling Max RT and RR, consecutive-failure gating for Max RT with RR, reflection recovery after GI leaves Ultra (#57), satin wrap reflection distances & Max RR glimmer fix (#100), finite reflection samples (#66), lamp shadow tile ordering (#60), **full-resolution sun shadows & Sharp Shadows** (#45), **Blackwell 616–620 sun-shadow fallback** (#48, #107), and **concrete road normal gradients** (#53).
- **Image, sky, weather & display:** **milder night lens-flare resolution floor** (#149, #201; 270 px ceiling, `div = 3` cap), **smoother tree LOD crossfade** (#154; 10 m default), **HDR gray shadow lift** (#252), **0.4 s VRR flicker fix** (#241), **HDR `+Inf`/NaN clamp** on plain RR-miss fallback (#94), **ultrawide Safe Zone**, **16:10 & ultrawide phone photos** (#109), **smooth weather fade** & `varied` weather fix (#32, #56), and **draw distance applied from the first world frame** (#68).

### Stability, Performance, CPU & VRAM
- **Faster Startup (#136):** integrates Faster Startup for the first world load in Native with a launcher toggle (by Zlizz3R, MIT).
- **Hybrid Intel CPU fixes (#49, #148, #209):** automatically detects shared-E-core hybrid CPUs, caps automatic `pc-reads` workers to 2, avoids automatic Full `ReaderShield` hitches (reported by leighstappen), keeps driver compile threads on E-cores (`LARP_DRIVER_THREADS=0/1`), and replaces Toolhelp thread snapshots with `NtGetNextThread` to eliminate 140–340 ms stalls.
- **Shader preload, warmup & cache resilience:** combined preload for driving-stall, `met.bin`, compute, and updated `often.bin` pipelines behind a bounded "Play now" wait window, unified RAM/commit caps, **stale driver-cache self-healing** (#98), and **driver shader cache preserved when `D3DSCache` is truncated**.
- **VRAM & memory stability:** **file-texture heap compaction allowed under severe fragmentation during streaming** plus paced compaction (#114), **idle 4K interface target release made opt-in** (`LARP_PC_RENDER_IDLE_TARGETS=1` to enable), lazy depth twins & idle eviction, deferred D3D12 releases with low-VRAM/retry handling (#73), 6–8 GB VRAM residency & RR headroom (#97, #105, #106, #110, #112, #117), idle DLSS memory release (#54), 2 GiB frame-data arena boundary fix (#224), coalescing short-address allocator (#200), granule `MEM_DECOMMIT` fallback (#177), failed texture upload & abandoned present list guards (#193, #194), and linear-clamp unused sampler fallback (#50).
- **Broad Native GPU, RT, PT, RR, CPU & streaming optimizations (#44, #46, #59, #63, #71, #74–#81, #87, #91, #99, #113, #116, #118–#122, #124–#131, #135, #189, #207):** batched DLSS/RR/RT/PT barriers and in-place PT lit output, precomputed reflected hit displacement, shared BLAS/RT build inputs, 64-entry L1 program cache & 8-shard PSO lookup, combined copy lists & queue coalescing, transient descriptor caching, packed texture transitions & deferred UAV restores, trimmed sparse SIMD uploads, reduced tile-copy lock contention, intact streaming submissions & 64-job upload split, third swap-chain back buffer on Streamline windows when FG is off, 5 auto workers with async compute below 24 threads, command-page lending & Zen 2 placement, retirement-order-independent GPU queue timing, fast non-raw record pre-filter, low-latency audio/film stutter fixes, fewer idle wakeups, and dynamic UI texture recheck stall fixes.
- **Frame rate, FG, crashes & tooling:** **map & pause menu follow player FPS cap** (#65, #137), **Reflex pacing under DLSS 2x FG cap** (#69), **3x/4x FG follow-game & pacing on RTX 20/30** with MFG Unlocker & DLSS INT8 coexistence (#67, #103), single long-frame DLSS-G resilience (#115), **cutscene-pause crash fix** (#145), **Pause menu Exit Game** (#95), **F10 timestamps & Streamline backbuffer hazard fix** (#111), **F9 1% lows fix** (#132), **hitch diagnostics** (#138) & **15 s stall thread stacks** (#62), **PE checksum & per-install stamp** on generated `native/tequila.exe` (#123), **PGO training build parity** (#216), and **Linux `VKD3D_CONFIG` `no_descriptor_heap`** (#251) & consistent `tequila` naming (#215).

### Prompts, Controllers & Mod Compatibility
- **New PlayStation & keyboard/mouse prompts (#140, #146):** redrawn button, stick, D-pad, key, mouse, and wheel icons across Native and Classic (drawn by Kole, triangle & supplemental keys by AeroWeak).
- **DualSense & Xbox controllers:** opt-in USB haptics chain, Haptics/Trigger Boost, touchpad map pan/zoom, and background pads (from GIN TONIC AMERICA); **Xbox impulse triggers** toggle with restored v0.7.1 strength (`LARP_IMPULSE_COMFORT=1` for softer).
- **Mod compatibility:** **ViceHook V2** startup order, **FasterMP 198 V7** adapter, **TrueKeys V2** mods-folder adapter, **Fluid Smoke Dynamics v4.1.7**, **Opus audio bridge**, **Enhanced Gore** overlay support, **`DynamicWeatherSeasons.asi`** weather hook yield (Ememas07/tequila #2), and harmless mods keeping Native CPU job hooks enabled.
- **Input & settings:** map POI snap & hidden Windows cursor, scripted minigame mouse-to-right-stick (#84), aircraft keyboard roll/throttle bindings & `GasRiseMs`/`GasFallMs`, **Alt+Enter persistence** & benchmark resettle (#52), atomic **`bindings.ini` save retry** (#51), and clean `settings.ini` handling for foreign keys.

### Classic version
- Smooth weather fades & `varied` weather fix (#56), heap corruption crash logging (#62), Full-detail reflections & upscale fix (#139), DLSS 5 Force On (#151), milder night lens-flare floor (#149), Pause menu Exit Game (#95), and new PlayStation / keyboard / mouse prompts (#140, #146).

## v0.8.1 (2026-12-28) — Stability, lower VRAM fragmentation, less GI ghosting and safer shader preparation

- **No shader pack rebuild required:** v0.8.0 shader packs (`render.pack`) remain compatible on NVIDIA and Intel cards.

### Native version: stability and memory
- **More resilient shader preparation:** a driver-compiler crash on one pipeline no longer stops Prepare Shaders on every start (`broken.rs`), and preparation caps its RAM use so the PC does not run out of memory (`filling.rs`). Progress is no longer double-counted after a final crash.
- **Better VRAM behavior on 8–12 GB cards:** buffer heaps drop from 4 MiB to 1 MiB to cut fragmentation, released texture slots are batched per frame, and Windows-evicted textures are tracked via PDH (`MOVED OUT` in the overlay above 64 MiB) and moved back into fresh VRAM heaps once headroom stays steady and respects the shared-memory reserve.
- **Shorter waits on rewritten textures:** textures rewritten repeatedly (such as video frames and small depth maps) wait at most 8 ms instead of 50 ms.
- **Safer ray-tracing structure inputs:** streamed memory whose buffer is already gone is copied temporarily instead of pinning the page in place; unannounced sibling ranges in the same 64 KiB granule and updates in later frames are always re-copied, and live buffers or in-place pages are left untouched.
- **Larger engine pools:** world object (3,000) and named-thing (60,000) pools are enlarged to prevent pool-full crashes.
- **Matching null descriptors:** empty UAV and SRV slots emit matching null descriptors instead of SRV-only nulls.
- **Low ray-traced reflections:** cars keep Medium's corner budget in Low ray-traced reflections (`LARP_RT_ROOM=0` disables it).
- **UI and input:** skips `DrawTextW` on empty strings in the F10 panel, and lets an input mod's virtual pad claim the player slot when no physical controller is connected.

### Picture
- **Lower CPU overhead by default (Native):** **Far RT Reflections** (`LARP_RT_FAR_OBJECTS`) is now an opt-in switch in Settings → Graphics (off by default) instead of forcing moving objects into ray-traced reflections from 1 degree at every quality level.
- **Steady Indirect Light is now off by default** (opt-in in Settings → Graphics; existing profiles are switched off once on upgrade and can be turned back on). When enabled, the updated `34fb51b8a0312e82` program keeps stable diffuse GI on glossy/translucent resets (including full `HOLD_COUNT`), rejects occluded foreground history, and releases stale shadow/light behind moving vehicles while keeping gather fills on the same plane.

### Classic version
- **Startup crash guards:** waits for uninitialized frame pools (`+0x31f50`), steps over the `+0x2279daa` stall breakpoint, and guards missing script-list entries (`+0x3de39f1`) while honoring `LARP_SCRIPT_GUARD=0` even when the parachute guard is active.

## v0.8.0 (2026-12-28) — Smoother native version, Marketplace, new picture options, sound settings and settings search

### Native version: smoother and faster
- **Fewer stutters on the first drives.** 659 more pipelines are compiled before play (by Marc Mas in #156), and a new version prepares its own programs once instead of compiling them while you play.
- **No wait on a stuck pipeline.** When one has been compiling for more than half a minute, what it draws is left out until it is ready. Before, every frame waited for it anew (from Darner by trustno1-coder, brought by Marc Mas).
- **Optimized GPU shaders:** 124 of the game's programs come in a shorter form that draws the same picture.
- **Textures arrive sooner:** the threads that bring them to the card go before the engine's waiting workers (by Marc Mas in #153), and first views no longer wait behind finer levels.
- **Memory goes back after a rush:** the buffers textures are loaded through are given back, also while others are in use (by Marc Mas in #155). A texture let go before it was loaded is no longer kept uncounted, so the memory limit holds (from Fidelity by 808squigg).
- **Steadier frame times** after a late picture or a changed FPS limit, and less work for the processor.
- **Less work with ray tracing off:** the engine's scene for the rays rests (from COROQ).
- **8 GB cards:** Ray Reconstruction no longer switches on and off when memory is short, and texture streaming is tuned for them (#112).
- **PCs with two graphics cards:** the dedicated one is chosen on its own (#110).
- **Updating from 0.7:** Prepare Shaders no longer stops with "pipelines cannot be kept". Pipelines kept from before are used again, and compiled anew only when they cannot be trusted.
- **The driver's shader cache is kept** on PCs where Windows has no cache folder of its own (#113, #114, #116).
- **When the graphics card stops,** the end of the log and `crashes.log` name what it was working on.

### Picture
- **RenoDX HDR**, next to HDR10: choose **Off**, **HDR10** or **RenoDX HDR** in the launcher, in the native version and in Classic. It rolls bright highlights off softly, keeps their colour and protects contrast in the shadows. HDR10 stays as it was. Uses the tone mapping of RenoDX by clshortfuse.
- **Yellow filter** (F10, native version and Classic): how much of the game's warm tint stays, from 100% (the game's own look, the default) to 0% (neutral). It applies at once and costs no performance (by Marc Mas, from Beer by Beer-XOF).
- **DLSS 5 neural rendering has four levels** on the Picture page of F10: Intensity, Local Structure, Local Tone and Skin Structure. The defaults are the model's own (by Marc Mas, options from Beer).
- **Sharp Sun & Night Shadows**, a new option in Settings → Graphics, off by default: sharper shadows from the sun with a wider range, and crisper shadows from lamps at night (by Peacerabbit).
- **Steady Indirect Light** (native version, on by default): light coming from other surfaces no longer flashes with DLSS and DLAA, for example on the shelves in shops (by Marc Mas, from Beer, Fidelity and Darner).
- **Ray-traced reflections reach farther** in the native version: cars and people come into them from farther away, at every quality level (by Marc Mas).
- **Sharper Textures**, a new option in Settings → Graphics for the native version, off by default: textures are loaded for the resolution of your screen and not for the smaller one DLSS or FSR works at. It uses more video memory.
- **Experimental Path Tracing** now sits directly under Max Ray Tracing. **Lite** adds contact shadows and guides the reflections. **Full** adds shadows from the sun and light bouncing from surfaces. It needs the native version and DLSS Ray Reconstruction.
- **Televisions and the beginning of a new game are no longer green** (from Darner and LMB).
- **Clouds:** an older shader pack or folder no longer brings the blocks back.
- **Native version:** a texture could show the wrong picture when the engine wrote a new view at the same moment (by albiiced, brought by Marc Mas).

### AMD Radeon and Intel Arc: early support
- **Tequila now supports AMD Radeon and Intel Arc cards, as early support.** It does not work on every card yet, and some cards can show picture faults: please report what you see. NVIDIA RTX stays the recommended choice.
- **AMD Foliage Fix (RX 6000)**, a new option for Classic, off by default: made for the dark, stair-stepped outlines around trees on the Radeon RX 6000 series. It applies to Play and to Prepare Shaders.
- **Native version:** the light estimate looks for the depth texture where AMD cards keep it.
- **Shader pack:** the changes for AMD apply only to the cards that need them. NVIDIA and Intel cards keep the shaders they had.

### In the game
- **Ray Reconstruction: Off, On or Force on**, in the launcher and in the F10 and F1 menus. **Force on** keeps it and Max Ray Tracing active on cards with less than 10 GB. It replaces the older switch in the launcher and takes your choice over (by Marc Mas).
- **No mouse arrow over the game with Keyboard and mouse off.** It still shows in our own menus and while another program is in front.
- **F9** starts as a thin strip in the corner. Press it again for a small card, and once more for the full panel.
- **F3** switches DLSS 5 neural rendering on and off while you play.
- **DualSense speaker:** all off, only the police radio, or all on. The radio now works alone, while phone and menus stay on your main output (by Marc Mas).
- **PlayStation triggers no longer vibrate while they zoom the map** (by Marc Mas).
- **5.1 and 7.1 outputs** get surround sound and not headphone stereo (#103).
- **Weather:** a weather cheat no longer stops the check that frees stuck weather (#108).
- **The game's own pause menu is back as it was**, without entries for Trophies and the Tequila menu. **F1** still opens the Tequila menu.

### Mods
- **Marketplace**, a new page in the launcher: add the address of a mod source, then browse, install, update and remove its mods. It comes without any source. A source on the web cannot reach into your own network, and one that does not answer no longer stops the update check of the others.
- **Homestead** loads first in the native version, and the other mods wait until it has found the game (by albiiced and Marc Mas in #146).
- **GameInput mods and TrueKeys** are supported in the native version, and the log names a mod that switches off work on the processor (#77, #87, #93).
- **VISE and other mod loaders** no longer take the low addresses the native version needs (#115).
- **MFG-Unlocker 1.8.2** (by Marc Mas in #148). The launcher says when another version is installed and has a button for the update. Its menu no longer opens over the native version on the first start.
- **For mod makers:** a mod can hear which Story Mode save was loaded or written (by albiiced and Marc Mas in #147).

### Launcher
- **Search settings:** one field over all tabs of Settings, in your language and in English. **Ctrl+K** opens it from every page (by Marc Mas in #122).
- **Settings → Sound** for the native version: output device, volume, mute in the background, speakers, latency, audio cores and real-time audio (from COROQ).
- **Report a problem:** one click makes an anonymized .zip with logs, crash records, facts about your PC, your settings and the list of your mods, and copies it so you can paste it. Nothing is sent on its own, and it holds no saves, memory dumps, screenshots or game files (by Marc Mas).
- **A start that fails says why.** You see the error itself, or what to check when there is none (by Marc Mas).
- **A warning before Max Ray Tracing is lost:** when too little video memory is free, you choose before the start to force it on, play anyway or cancel (by Marc Mas).
- **Without Resizable BAR** the launcher tells you before Play what to change and where to check it (by Marc Mas).
- **A new folder plays without a visit to Runtimes:** the Direct3D 12 component is put in place on its own (by Marc Mas).
- **`--play`** starts the game with your saved settings and without the launcher's window (#97).
- **The fog filter** can be set in the launcher and is kept from the start of the game.
- **Moving saves** waits for an antivirus or OneDrive that has one open.
- **The opening film** is the first thing you see. The page no longer shows before it.
- **Taskbar icons** of the launcher and the native window are right again (by Marc Mas).
- **Linux:** the scripts start `tequila.exe` (#25).
- **Discord Rich Presence is off by default.** You turn it on in the launcher under Settings.

## v0.7.2 (2026-12-26) — Trophies, fixes for the native version, mods and Series S

**Your shaders are kept** when you come from 0.7.1: only the one for fog is made again.

### Trophies
- **The game's 54 trophies, on your PC.** A new **Trophies** page in the launcher shows the ones you have and how far you are with the others. Those worth 50 G or more have a golden cup and a sound of their own.
- **A notice in the game** when you unlock one, in the colours of your theme with a soft sound.
- **Make it yours:** **Customize** on that page has three sizes, six places on the screen, and how loud it is.
- **Classic and native** share the same list. What your save already has is taken over at the first start, without a row of notices.
- **On by default;** **Record trophies** on that page turns it off. It stays on your PC and has no link to an Xbox account.

### Fixed in both versions
- **Fog and clouds:** one of our programs wrote its light into the wrong textures (found by Stervakim in #91, by Marc Mas in #95).

### Fixed in the native version
- **It starts with ray tracing off** (#55, #59, by Marc Mas in #96). It closed there with 0x80000003.
- **Series S: pitch-black shadows** (#55, by ssobii2 in #57, with pictures before and after). In that mode a program of the game wrote past the end of its list and wiped the settings of the light probes behind it. This may help with the white glare too, but that is not confirmed.
- **Textures that were already gone** no longer stay in use by the graphics card, which could show wrong textures or end the game (by spidercraft in #60).
- **Roads, walls and floors seen at a flat angle are sharp:** 16x anisotropic filtering on every surface texture (from Darner). `LARP_ANISO_ALL=0` goes back.
- **Stains and markings** no longer lose whole squares of 8 by 8 pixels (from Darner).
- **Moving objects no longer go missing from ray traced reflections** in crowded places, on cards with 10 GB or more (from LMB).
- **HDR:** no more white dots with sharpening (from Darner).
- **Sound no longer drops out at high frame rates,** and saving works at any frame rate (from LMB).
- **Phone camera:** its picture is no longer too bright. The dark edges when aiming and driving fast follow your setting (from LMB).
- **Loading screens and the main menu stop at 60 FPS,** so the graphics card no longer runs at full load there. The pause menu, the map and the game are not capped. `LARP_LOADING_FPS=0` turns it off.
- **Frame Generation** starts once the picture is steady after a loading screen, and its panels are drawn right in borderless.
- **Windows 10, and Windows 11 before 24H2:** the native version can start there with Resizable BAR on and Windows' Developer Mode on. The message says what is missing (#61, by Marc Mas in #67).
- **RTX 20 and other cards Windows says no for:** NVIDIA's driver is asked for the memory too, without a setting (by Marc Mas in #67).
- **PCs without Resizable BAR stay on the classic version,** which is much faster there. `LARP_PC_RENDER_SHARED=1` starts the native one anyway, at 7 to 15 FPS (by Marc Mas in #67).
- **PCs with two graphics cards:** the card that was checked is the one that is used.
- **Cards under 10 GB:** Max Ray Tracing stays off where Ray Reconstruction would have to step aside for lack of memory. F10 shows if it is really on (by Marc Mas in #73).

### Mods
- **New Mods page:** drop a `.zip`, a folder, a `.dll` or an `.asi` on it, or use **Add files…** and **Add folder…**. It asks before it replaces a file, says when a mod cannot load and why, and **Remove** keeps the mod in `mods\removed`.
- **Mods made for the classic version, and VISE, load in the native one too** (by Marc Mas in #66).
- **MFG Unlocker's dynamic mode** works in the native version, also with a DLSS preset of your choice (by Marc Mas in #74).

### Controllers
- **First-person shortcut** for controllers, off by default, in F10 of the native version: Square/X with D-Pad Down, L3 with R3, or a Steam grip (from LMB).
- **Xbox controllers:** vibration follows the game's slider and no longer stays on (by Marc Mas in #66).
- **PlayStation button pictures** corrected (by Marc Mas in #35).
- **A button that is stuck when the controller connects** is ignored until it is let go (from Darner).

### New options in the native version (F10, all off or neutral by default)
- **Sharper textures**, **Color temperature**, and the strength of the dark screen edges without a restart (from Darner).
- **NR Passes** and **NR Color Tone** for DLSS 5 neural rendering (from Darner).

### Launcher
- **Lists (resolution, aspect ratio, DLSS and the others) open in the look of the launcher,** no longer as a grey Windows list.
- **Prepare Shaders works for the native version** (by Marc Mas in #52): prepare everything before you play.
- **Import from Previous TEQUILA**, in PC Setup: brings your saves, settings, keys, mods and compatible shaders from another folder. It only copies, and backs up what is there first.
- **NVIDIA shader cache:** the button works on Windows accounts that are not administrators.
- **Keybinds** opens even when `bindings.ini` has lines Tequila does not know, and keeps them (#54, by Marc Mas in #75 and timorjay in #70).
- **All 14 translations** have the new texts.

### Not tested
- Tested on one PC (RTX 4080 SUPER, Windows 11). Windows 10, AMD cards, cards without ray tracing, PCs without Resizable BAR and PCs with two graphics cards were not tested by us.

## v0.7.1 (2026-12-26) — Native PC version: the update brings all its files

**Your shaders are kept:** nothing is rebuilt when you come from 0.6.0 or 0.7.0.

### Fixed
- **Native version: the automatic exposure waits for its measurement to be reset**, as the classic version already did. This may help with the white glare some players get in Series S mode, but that is not confirmed.
- **The native version's files now come with the update.** The updater of 0.6.0 left the `native` folder out, and the launcher then said **Files missing**. `tequila.exe` now carries every file the native version needs, its Direct3D 12 component included, and puts them in place when you turn it on.
- **The native version showed "v0.6.0"** in the performance overlay and in the F1 menu. It was only the label.
- **Native version: the Ray Reconstruction preset (D, E, F) is now saved** and used again at the next start. The PS5 Pro and Series S/X presets put it back to Auto.
- **DualSense: the phone and menu sounds play on your main output again** (#44, by SPIN0ZAi). They went to the controller's speaker by default. **DualSense Speaker** in Settings → Keybinds sends them there again; it is off once for everybody.

### Launcher
- **Keyboard and mouse**, in Settings → Keybinds: turn it off to play with a controller only. From the next start the game ignores both, and the cursor stays free for other apps.
- **Aspect ratio**, in Settings → Graphics (after VK): 16:9, 16:10, 21:9, 32:9, 3:2 or 4:3. It sets Resolution to the largest size of that shape that fits your screen. With **Window mode** on Windowed you get an ultrawide window on a 16:9 screen.
- **14 more resolutions**, 1920x800, 2560x1080, 3840x1600 and 5120x1440 among them, grouped by shape in the list.
- **Hide Pipeline Banner** (#4), in Settings → Graphics: hides the "Compiling pipelines" bar. The pipelines are still made in the background.
- **When the native version does not start, the launcher says why** next to "playing the classic one", instead of leaving the reason in `tequila.log`.
- **PC Setup** no longer reports files as missing when Tequila makes them itself at the first start.

## v0.7.0 (2026-12-26) — Native PC version (experimental), faster textures, new launcher

**Your shaders are kept:** nothing is rebuilt when you come from 0.6.0. The classic version stays the default.

Figures below were measured on one PC (RTX 4080 SUPER, Core i5-14600KF, 32 GB, 3440×1440) with VIrage. The gain depends on your PC and on the place.

### Experimental: Native PC renderer (off by default)
- **A native Windows version of the game, made on your PC from your own copy.** Turn it on with **Experimental: Native PC renderer**, in Play or in Settings → Game & Paths. If it cannot start, the classic version starts instead and says why.
- **More FPS in the city:** 42.1 FPS against 30.0 for the classic version over about 35 minutes of laps (26 of 26 laps each), P99 frame time 28.8 ms against 39.8 ms, and no hitch over 100 ms in either.
- **The first start prepares it once.** It can take half an hour or more. The progress is shown in the Play tab, with **Play now** as soon as the game can start and **Cancel**. Tequila comes with a list of 83,596 pipelines, so they are built before you play instead of during the game.
- **Works with** DLSS, Ray Reconstruction, Frame Generation 2× (and 3×/4× on RTX 40 with `MFGUnlocker.dll`), 4K HDR, ultrawide, screen effect switches and `.asi` mods.
- **Same saves, settings, keys and mods** as the classic version. Options that have no effect there are dimmed and explained.

### New
- **FPS caps above 60 without Frame Generation** (by CubanLegend, after VK): 80, 100, 120, 144 and 240 in the launcher and in F10. The game itself used to stop at 60. How far it goes depends on your PC and on the scene: in the city the processor or the graphics card is often the limit before the cap is.
- **Shader progress** (by Katkat95): the first start shows how many pipelines are made each second and about how long is left.
- **Frame Gen Camera** setting: Real (default) or Projection, to try if generated frames look wrong on your PC.

### Smoother
- **Textures arrive faster (#19):** more loading threads on hybrid Intel processors, more texture upgrades per frame when video memory is free (20, 10 or 5), and a limit of 48 MB per frame so that they do not cause hitches.
- **Uploads are sent ahead of the frame on NVIDIA.** `LARP_PRELUDE_UPLOADS=0` goes back to the old way.
- **Behind menus and black screens,** the graphics card is kept awake by a thread that adapts, instead of fixed waits.
- **Frame Generation 3× and 4× on RTX 40** are paced like 2×.
- **DLSS neural rendering** waits longer before it tries again after a slowdown (from VK 0.9.2).

### Fixed
- **Mods** (by Marc Mas) load once the game is mapped and ready, instead of before it.
- **Ultrawide pause map** (by moistman7): the icons on the map keep their right shape instead of being stretched sideways.
- **Ray Reconstruction** gets the right camera direction.
- **Launcher** (by Katkat95): the top bar no longer overlaps in narrow windows, number fields are wide enough for their numbers, and the French update texts are complete.

### Launcher
- **Redesigned** in its four themes (Vice, Obsidian, Paper and Ink), with a cleaner Play page and Settings.
- **3D chrome intro** of about 3 seconds. Click or press a key to skip it; About plays it again.
- **Nothing runs behind the game:** animations, timers and checks stop while you play.
- **Clearer help:** shows whether `MFGUnlocker.dll` is there for 3×/4× on RTX 40, and explains crashes in `nvgpucomp64.dll`.
- **All 14 translations** have the new texts.

### Known limitations / not tested
- Wheels can still flicker in generated frames (#3).
- The input lag of Frame Generation 4× was not measured on screen.
- Reports on 8 GB cards (#38, #39) and on PCs with two graphics cards (#37) are still open.
- We did not test this build on RTX 50 or low-memory cards. AMD and Intel cards are not supported.
- The native version can use more or less video memory than the classic one, depending on the PC.
- In French, the title "Ready to play" stays in English.

### Credits
Thanks to **VIrage-bench**, **TrustNo1** (Darner), **skuza** / **skuzadev** (VK up to 0.9.2), **larp-more-better** (LMB up to 0.8.1), **CoinTosser** (Hustler), **MochaMishu** (LarpSandwich Native), **WaterFB** (PadLights), **Marc Mas**, **CubanLegend**, **Katkat95**, and **moistman7**. See [ATTRIBUTION.md](ATTRIBUTION.md).

## v0.6.0 (2026-12-23) — Max Ray Tracing, smoother play, less input lag, DualSense

**Your shaders are rebuilt once:** the shader translator changed. The first start takes longer, later starts are fast again.

**If you use a preset, press it again once:** Series X and PS5 Pro have changed.

Most of what is below was measured or tried on one PC (RTX 4080 SUPER, Intel i5-14600KF, 32 GB). If something is not better for you, send a Support Bundle from the launcher.

### New
- **Max Ray Tracing, sharper reflections (Beer RR by larp-more-better):** DLSS Ray Reconstruction gets the raw reflection rays instead of reflections the game has already blurred. Water, wet roads, glass and car paint keep more detail, and car windows and paint crawl with less noise while the camera turns. It needs DLSS with Ray Reconstruction and takes effect at the next start. In the launcher: Settings → Graphics. In game: F10. Off by default; the PS5 Pro preset turns it on for cards with 12 GB or more. It uses more video memory than Ray Reconstruction alone, so watch the memory line in F9 on a card with 8 GB.
- **PS5 Pro preset:** Max Ray Tracing is on in it for cards with 12 GB or more. And it changes graphics options only now: frame generation, the FPS limit, Reflex, the view, draw distance, crowds and traffic, screen effects, sharpening and the overlay stay as you set them.
- **DualSense haptics (by Marc Mas)** over USB and Bluetooth, with the strength and the engine feel of the PS5 version. The **controller's speaker** plays phone calls, the police radio and interface sounds, with or without the cable. With headphones in the controller they stay on your normal sound output. Each has its own volume.
- **Light bar and controller lights (by Marc Mas):** the light bar no longer turns off or stays on one colour after switching windows, and DualSense and Xbox / other controllers have separate settings. RGB lights of other controllers such as GameSir work too (PadLights by WaterFB). Your own can be added in `PadLights.ini`.
- **Photo Mode pictures** are saved to `Pictures\Grand Theft Auto VI`, with HDR on too.
- **Discord Rich Presence:** friends see that you are playing and what you are doing. It is on by default: Settings → Game & Paths → Discord Rich Presence turns it off.
- **Portuguese (Portugal)** in the launcher, beside Portuguese (Brazil).

### Smoother
- **Fewer stutters:** upscaler features, ray tracing passes and texture heaps are made ahead of time instead of in the middle of play, and F10 no longer holds the picture while it is painted.
- **Far fewer stutters after the pause menu and after black screens:** the graphics card fell asleep there and took a quarter of a second to wake up. It now stays awake, for up to three minutes. In our test five to six slow frames after every return are gone, about one is left.
- **Less input lag with Frame Generation 2x** where the graphics card is the limit: the game no longer works ahead of it. In our test the delay went from about 65 to 53 ms.
- **Textures and objects are read in the order the game needs them.** The ones it waits for no longer stand behind ones it can do without.
- **Less work for the graphics card:** 50 new and about 100 revised hand-written shaders for lighting, sun shadows, fog, clouds and ray tracing.
- **Less video memory:** heaps that are no longer needed are given back, small textures and buffers share heaps, and old render targets go before a quality change makes the new ones. Trimming on 12 GB cards no longer has gaps.
- **Intel P+E processors:** the launcher's "Intel P+E cores" profile records on eight threads instead of five. In a busy city scene this gave 36 instead of 31 fps on an i5-14600KF.
- **RTX 20 and 30 cards:** DLSS uses model K by default instead of M, which costs these cards 14 to 24% of their FPS in press tests, and more memory. M can still be chosen in the launcher (DLSS Render Preset).
- **PCs short of memory:** the game no longer stops for a moment to give memory back.
- **Faster loading:** the game's code is prepared on several threads and the waits while a save loads are shorter.

### Fixed — picture
- **Draw distance really moves objects.** Until now the setting changed the grass and nothing else, because the game put its own distance back. Above 100% things far away keep their detail for longer and cost more processor time, below 100% a slow processor gets some FPS back.
- **Tree quality above Medium no longer makes trees vanish.** Trees far away keep their leaves for longer instead. It takes effect at the next start.
- **Series S mode, much less noise:** textures no longer show stripes and dots that change with every frame. The console sharpens its textures by hand, far too much for DLSS, FSR and XeSS, so that is left out with them.
- **Shadows:** no more shimmering edge of the sun's shadow (most visible behind moving cars), and no more dark, flickering blocks in the shadows of lamps.
- **People in the PS5 Pro and Series X presets:** skin and clothes were one step less sharp than on the console.
- **Interface smeared in generated frames:** DLSS Frame Generation is now told where the interface is (not yet in HDR at 4K).
- **Black dots:** a broken pixel in the picture given to DLSS is filled from the pixels around it. FSR and XeSS now get the same cleaned picture.
- **Layers of dirt or paint** that showed through where they are painted over.
- **HDR that Windows or the screen refuses:** the game now draws for SDR instead of showing wrong colours, and F10 says why.

### Fixed — freezes and crashes
- **The game standing still for good** when it leaves one of its own locks taken: the lock is given back, and the log says which one it was.
- **"Precompiling shaders" that never ends:** the game goes on when a graphics driver stands still for too long there. It never happened on our PC, so tell us if you still see it.
- **Crash when a script reads something that no longer exists,** reported with older saves: the game goes on instead. Tell us if you still see it.
- **Crashes during missions** when the game looks for something that is not there, and when the processor is overloaded.
- **Streaming when Windows is short of memory:** a failed read is tried again instead of being given up.
- **Weather stuck after a mission or a script.**
- **After a crash of the graphics driver** the next start writes down what the card was doing, for the Support Bundle.

### Fixed — F9 panel and alerts
- **No more false alarms:** "VRAM FULL", "LOW MEMORY" and "CPU BOUND" now show only when they are true and last.
- **F11 dismisses an alert everywhere:** the bar at the top and the red block in F9 both go, for the rest of the session.

### Fixed — controls, saves and launcher
- Quick presses on a controller are kept when a frame is slow, and PlayStation controllers are read while rumble is being sent.
- Mouse wheel notches no longer run together, and turning the wheel back works at once.
- Changing one key in F10 no longer moves others, and a bad line in `bindings.ini` no longer turns the keyboard and mouse off.
- The mouse comes back at full rate after an overlay such as NVIDIA's (Alt+Z) is closed.
- Saving no longer fails while a virus scanner or a sync client looks at the new files, or while DLSS 5 is on.
- A launcher setting this version does not know no longer blocks Save and Play.
- The launcher's window buttons are inside the window in every language (in French and German, among others, the close button was cut off), and the window no longer stands still while settings are being saved.

### Known issues
- Changing the DLSS mode in F10 can hold the game for one to three seconds.
- Memory use still grows in long sessions. On a card with 8 GB the frame rate can stay lower once the memory was full, until the next start.
- Frame Generation 4x still has more input lag than 2x.
- A few new launcher options are in English in some languages.

### Credits
Thanks to **Marc Mas** for the DualSense, light, photo and Discord work, to **larp-more-better** for Beer RR and the DualSense audio code, to **WaterFB** for PadLights, and to **skuza** and **skuzadev** (VK) for fixes adapted from v0.9.0 and v0.9.1. See [ATTRIBUTION.md](ATTRIBUTION.md).

## v0.5.2 (2026-12-21) — Less grain and flicker, fewer freezes

**No shader rebuild:** the shader translator is the same as in 0.5.1, so your shader cache is kept. Only the two local shadow shaders below are rebuilt, in a fraction of a second.

### Fixed
- **Grainy shadows on and around characters:** the local shadow denoisers summed nine samples without averaging them, so the packed shadow value overflowed. Shadows from street lamps, car lights and other local lights are clean again.
- **Lighting, car and texture flicker with Frame Generation or when VRAM is full:** stale cached descriptors are no longer reused mid-draw, constant buffers are never read past their end, swapped textures are no longer sampled from their old copy, and views still in use are kept when VRAM pressure rises suddenly (notably on 8 GB cards). The lighting split (`LARP_P11_SPLIT`) is now opt-in.
- **Phone selfie preview stayed black:** texture readbacks now keep the bytes they do not copy and honor the destination position and the source mip size.
- **Streaming freezes and RAM growth in long sessions:** the cache of texture shapes is bounded and frees evicted entries outside its lock, and large DirectStorage decompressions are accounted for and retried after freeing optional cache copies when RAM runs short.
- **Missing or broken ground when VRAM runs out:** shared texture memory keeps each tile at its place across holes and repeated pages.
- **Wrong VRAM figures in the F9 overlay:** shared memory spill, retained pipelines, overlay buffers, descriptor and query heaps, and the DLSS, Ray Reconstruction and Frame Warp scratch memory are now counted. Cold texture trimming also keeps running when Windows lowers the VRAM budget.

## v0.5.1 (2026-12-20) — Update fix, fewer gunfight stutters, rebalanced console presets, sharper cars

**No shader rebuild:** the shaders and the shader translator are the same as in 0.5.0, so your shader cache is kept.

### Fixed
- **Stutters in gunfights and busy streets:** the per-frame GPU heap pass now runs on several CPU threads, repeated copies are skipped and streaming work is spread more evenly (by recompdev). In our gunfight test the worst frames went from about 280 ms to 45-55 ms, with less VRAM used.
- **Black photos from the in-game phone:** the photo was read back with the wrong row layout. Photos you take and send now show the picture.
- **PS5 Pro preset turned HDR off:** it now keeps your HDR, HDR calibration, gamma and display mode as they are.
- **"Unsupported shader pack entry" when updating from 0.4.3:** the 0.4.3 updater refused the new `shader-replace/raw/` folder, so the whole update. The raw Ray Reconstruction shadow programs are now built into `tequila.exe`, and the updater skips a shader folder it does not know instead of failing.
- **Series S, Series X and PS5 Pro presets rebalanced:** switching console now adjusts the graphics to match (your previous `settings.ini` is backed up; ↺ restores it).
- **Blurry or blocky car liveries and faces up close:** profiles started on Series S, whose texture pool is 3977 MiB instead of 6236. PCs with a 12 GB or larger card now start on Series X, and older profiles on Series S move to Series X once on such cards. 8-10 GB cards keep Series S.
- **Freezes on PCs short of RAM:** the driver shader cache is trimmed once when RAM runs short again, not every 30 s (each trim made the next pipeline compilations reload it).

## v0.5.0 (2026-12-20) — Smoother, lighter on the CPU, cleaner launcher, launcher in 14 languages

Built on v0.4.3, with VK v0.8.0/v0.8.1 and larp-more-better v0.7.0 work adapted in. Not every fix below has been confirmed in game yet: if one is still there for you, send a screenshot and a Support Bundle from the launcher.

**Your shaders and pipelines will be rebuilt once:** the shader translator and the shader cache identity changed.

### Fixed — smoothness and streaming
- **Stutters (frame hitches), worst while the world streams in:** deferred command-list translation ("thin") is now off by default. In a warm-cache A/B it removed every `thin_wait` hitch (29.8 to 11.9 hitches per minute) with the same average FPS. `LARP_DEFER_LISTS=1` turns it back on.
- **Distant building lights loading late in a plane or a fast car:** background streaming reads at normal I/O priority and night pipelines are kept in memory. `LARP_DSTORAGE_LOW_IO_PRIO=1` and `LARP_COLD_PSO_EVICT=1` bring the old behaviour back.
- **Road textures loading late when driving fast:** urgent DirectStorage requests go first and redundant streaming work is skipped during bursts.
- **Textures stuck half-loaded:** a streamed texture whose read failed or finished partly is read again and repaired, and in-flight streaming slots are no longer reused before DirectStorage is done with them.
- **FPS drop when aiming with a scope or binoculars:** CPU fence waits no longer settle every frame in flight.
- **Low physical RAM:** the driver shader cache is trimmed again every 30 s while RAM pressure lasts.

### Fixed — visuals
- **Black squares / blotches in the sky and with DLSS below Native:** the ray-tile sort shaders now wait for the whole group before their wave scan (larp-more-better v0.7.0). `LARP_F1_FAST_SCAN=0` restores the v0.4.3 behaviour.
- **Flickering object textures on RTX 50 cards:** constants read at a computed offset are no longer promoted to root constants, which had no bounds check. `LARP_PROMOTED_CBV_BOUNDS=0` turns the guard off.
- **Moving light on trees and grass at night:** distant street lamps are sampled as cube arrays again, and the GI probe spacing no longer stays stuck at the Ultra value after switching to High. A Global Illumination change in F10 now applies at the next start.
- **Reflections, sampler sharpness and the RT fallback:** filtering and sharpness fixes, and lamp and decal shader rules corrected.
- **Ray tracing shaders** no longer read hit data of a ray that hit nothing (VK v0.8.0), and terrain texture indices are clamped.
- **GPU barrier ordering:** some merged barriers could drop a wait the game asked for (possible flicker or corruption); they no longer do.
- **Weather stuck on one cycle:** the weather fix (larp-more-better v0.7.0) is now on by default. `LARP_WEATHER_FIX=0` or the launcher toggle turns it off.

### Fixed — stability and frame generation
- **Crash or 30 s hang while working out at the gym:** the dynamic descriptor heap no longer fragments, and DLSS Frame Generation never presents without its depth and motion inputs.
- **XeSS Frame Generation:** starts on NVIDIA and AMD, falls back to FSR FG when Intel's proxy fails, presents without tearing (`LARP_XESS_ALLOW_TEARING=1` restores tearing), and now gets correct XeLL frame markers and frame times, so it paces like DLSS FG.
- **Opening the phone paused DLSS 5** for 300 frames on 16 GB cards.
- **Overlay and mod windows** (Discord, Steam, etc.) are no longer taken for the game window (VK v0.8.0).
- **Ultrawide:** the patch is applied before any hook runs, so it no longer races with image loading.
- **GPU crashes** now write one DRED report to the log, so Support Bundles explain them.
- **Map:** keyboard navigation works again.

### Improved — CPU and performance
- **Intel CPUs (and any CPU without SSE4a):** an instruction the game runs every frame (`insertq`) raised thousands of exceptions a second; it is now patched to native code where it first runs (VK v0.8.0 / larp-more-better v0.7.0). `LARP_PATCH_INSERTQ=0` turns it off.
- **Thread placement:** spin loops calibrated for Intel 12th gen and later, Intel and Ryzen placement tuned, and on Ryzen with two CCDs (e.g. 9950X3D) frame threads stay on the V-Cache CCD.
- **Reflex** pacing adapts to CPU load (`LARP_REFLEX_CPU_SLEEP=always/never` overrides it).
- **Fewer CPU stalls:** the global table lock is now per block (VK v0.8.0), native command lists close on the recording worker, and idle join and audio work is skipped.
- **Audio:** tiled reverb, parallel audio, faster SILK and XMA decoding, faster BC7 (VK v0.8.0 / larp-more-better v0.7.0).
- **GPU:** about thirty replacement shaders tuned one by one, translator optimisations, cheaper DLSS input cleaning (one pass instead of two).

### Improved — VRAM
- **8 GB and 12 GB cards and long sessions:** VK v0.8.0/v0.8.1 memory changes, smaller ray tracing slabs on cards under 10 GB, idle Ray Reconstruction guides and frame generation copies released, idle texture memory and unused pipelines released (`LARP_VRAM_TRIM=0` turns it off).
- **Launcher:** Auto ultrawide estimates VRAM at the native resolution, and F9 shows fractional VRAM.

### New look
- **Cleaner launcher and overlay:** new panels in the launcher and in game, with a new frame-time graph in F9.
- **F9 and F10 redesigned:** a quieter, minimal F9, pipeline bar and alerts; F10 in the same style, now usable with the mouse, plus an F9 opacity setting.
- **Cleaner type and no outlines:** Unbounded display type for headings, tabs and big numbers; outlines and rims removed everywhere.
- **New launcher background art.**

### Launcher
- **Share settings:** Export saves your graphics settings and launch options to one file, Import loads a friend's. Resolution, HDR calibration, folders and owned content stay on each PC, and your current settings are backed up first (Restore Previous brings the graphics back).
- **PS5 Pro preset** now sits beside Series S / Series X on the Play page, lights up while it is applied, and has a one-click restore.
- **Languages:** a Language option in Appearance with 14 languages plus Auto (system language). In-game F9/F10 stays in English for now.
- **Updates:** the version check survives GitHub rate limits, and downloads are verified.
- **Portable mode** (`tequila-portable.txt` beside the launcher, VK portable markers recognised too), safer DLL loading, hardened PS5 Pro preset.
- **Shader cache:** profiles imported from VK no longer write Tequila's shaders into VK's own cache folder, and the cache identity follows the effective settings (VK v0.8.1).

### Controllers
- **DualSense:** speaker peak limiter and live controller lighting.

### Opt-in, off by default
- Raw sun and lamp shadows for Ray Reconstruction (`LARP_RAW_SHADOWS=1`) and the RR guide decode fix (`LARP_RR_GUIDE_DECODE=1`), adapted from NEAT v0.2.0; submit-ahead worker (`LARP_SUBMIT_AHEAD=1`), RenoDX HDR hook (`LARP_RENODX=1`), offline achievements.

### Known issues
- Some tiled cloud / sky rectangles can still appear: the same issue is open upstream in VK.
- ASI mods turn off the job-system CPU hooks (as in 0.4.3), so a little more CPU use with mods.

### Credits
Thanks to **Devcloud**, **saintsrfb**, **Dark**, **Wr250r**, **exotxmarzog** & **Aces** for testing the 0.5.0 builds, to **skuza** (VK) for fixes adapted from VK v0.8.0/v0.8.1, to **larp-more-better** for its v0.7.0 fixes, to **NEAT** (clemthohere) for the Ray Reconstruction raw shadows, to **sov87** for the weather fix, and to every contributor in [ATTRIBUTION.md](ATTRIBUTION.md).

## v0.4.3 (2026-12-19) — T-pose fix, DLSS 5 back, black squares fix

0.4.2 said the NPC A-pose was fixed and it was not fully. This fix was tested in game by players before release.

**Updating from 0.4.2, 0.4.1 or 0.4.0: your shaders and pipelines do NOT need to be rebuilt.**

### Fixed
- **T-pose / A-pose characters:** heap prerecording (`LARP_HEAP_AHEAD`) is now off by default. It recorded descriptor refreshes ahead of the frame, so a skeleton the game wrote afterwards was shown one frame late, in its bind pose. This also fixes the split-second A-pose when putting on a hat or glasses. `LARP_HEAP_AHEAD=1` turns it back on.
- **DLSS 5 (neural rendering) paused itself:** with DLSS Frame Generation and the MFG Unlocker both active, the openNR route paused DLSS 5 on RTX 40 cards, so it never ran. It now keeps running. Set `LARP_NR_DIRECT_LEGACY=0` to get the old pause back if your card misbehaves with that combination.
- **DLSS 5 turned off every other launch:** closing the game normally ended the process without clearing the DLSS 5 session marker, so the next launch thought the game had crashed and disabled DLSS 5 for that run ("Previous NR session was interrupted"). A normal close now clears it.
- **Black squares with DLSS below Native, and in the sky:** DLSS now reads cleaned copies of the colour and motion-vector inputs. Invalid values (NaN / infinity) there were kept in DLSS's history and grew into black blotches. Not confirmed in game yet: if you still see them, send a screenshot and a Support Bundle. `LARP_DLSS_SANITIZE=0` turns the cleaning off.
- **ASI mods stopped working since 0.4.0:** the job-system CPU hooks added in 0.4.0 (from larp-more-better) clash with most ASI mods. When mods are loaded from `mods\`, they are now turned off, so the mods work again; players without mods keep them. Expect a little more CPU use with mods. `LARP_MODS_KEEP_JOB_HOOKS=1` keeps them on.

### Improved
- **Support Bundle:** it now describes the last game session instead of the last 300 lines of the log, which often covered only a menu. It lists the session's key lines (version, GPU, settings and setting changes, how the game ended), every warning and error once with its count, then the last 300 lines without the periodic counters. It is still anonymized.
- **Launcher picks the right engine:** extracting a new release into a new folder and starting its launcher kept running the `tequila.exe` of the old folder. When the engine beside the launcher is from the same release and the saved one is not, the launcher now switches to it.
- **CPU Profile Auto on large Intel P+E CPUs (24+ threads, e.g. Core Ultra 9 275HX, i9-13900K):** Auto now picks 8 Subrender Workers with Async Compute Off, as for AMD X3D. A tester gained 3-4 base FPS with it. Smaller Intel hybrids keep 5 workers with Async Compute On. Custom settings are not touched.

### Credits
- Thanks to **Yol**, **Mj** and **Toxik** for testing the T-pose fix in game before release, and to **Devcloud** for tracking down the ASI mod clash.

## v0.4.2 (2026-12-19) — NPC flicker fix, calmer CPU after an update

**Updating from 0.4.1 or 0.4.0: your shaders and pipelines do NOT need to be rebuilt.** The first start after updating takes a little longer on the loading screen while Tequila re-indexes the pipelines already on disk. That happens once.

### Fixed
- **NPC flicker and see-through A-pose characters:** 0.4.1 stopped building most quad-mask pipeline variants at startup (about 560 instead of about 13,700). Those variants draw the game's dithered fades, such as people spawning in. Without them, a fading-in NPC, still in its bind pose and meant to be almost invisible, was drawn fully opaque for a frame, and DLSS / frame generation smeared it into a ghost. Startup builds them again as in 0.4.0. A fade that is nearly invisible is also no longer drawn whole while its variant is still being made: it draws no pixel, and its animated vertices are still computed.
- **CPU at 100% during the first session after an update:** 0.4.1 lifted the in-play pipeline compile cap whenever the backlog was large, which also happened in the open world. The cap is now lifted only on menus and loading screens, and two workers compile in the open world as in 0.4.0.

## v0.4.1 (2026-12-19) — ragdoll A-pose fix, lighter pipeline loading, two experimental launcher tools

**Updating from 0.4.0: your shaders and pipelines do NOT need to be rebuilt.** Existing caches stay valid and nothing is recompiled. The first start after updating takes a little longer on the loading screen (a few minutes) while Tequila re-indexes the pipelines already on disk. That is expected and happens once; later starts are as fast as before.

### Fixed
- **One-frame A-pose on ragdolls and skinned characters:** the sharded global-table lock (on by default in 0.4.0) could let a table rewrite land while a draw was reading it, so a draw bound an empty entry for one frame and the body snapped to its bind pose. Rewrites are fully serialized again; sharding is opt-in with `LARP_LOCK_SHARD=1`.
- **Heavy CPU/RAM use while pipelines load:** the in-play compile cap is lifted while the backlog is large (2048 or more), startup quad variants are only built when prewarm asks for them or they were drawn before, and the driver cache is trimmed as soon as physical RAM pressure starts.
- **Quad prewarm** now defaults on only from 40 GiB of RAM (existing configs are reviewed once).
- **DualSense speaker** is off unless `LARP_DS_SPEAKER=1`.

### Launcher & overlay
- **DLSS:** the default Super Resolution preset is labelled `Default (M)`.
- **F9 / F10 overlays restyled:** cleaner cards, one accent colour for metrics, a smaller compact F9 view (FPS, GPU, VRAM, 1 % low; a warning line only under memory pressure) with the other stats and the VRAM pool breakdown in the Full view.
- **CPU Profile (experimental):** Auto / AMD X3D / Intel P+E cores / Safe / Custom. A profile sets Subrender Workers and Async Compute at launch (X3D: 8 workers, async off; Intel P+E and Safe: 5 workers, async on). Auto detects hybrid cores and X3D parts and says what it found. Custom, the default, keeps your manual values. Values are still being tuned with tester feedback.
- **Copy Support Bundle (experimental):** a button in the Console tab copies an anonymized report (version and build id, CPU, GPU, VRAM, RAM, OS, launcher settings, `LARP_*` values, last 300 lines of the launcher log) and saves it to `logs\support-bundle.txt`. Your user folder and user name become `<USER>`, personal paths are cut down to file names, and tokens, passwords and webhook URLs are removed.
- `tequila-portable.txt` next to the launcher marks a portable install.

### Credits
- The CPU Profile and Support Bundle ideas come from a friend of the project. Thank you!

## v0.4.0 (2026-12-18) — visuals, smoothness, multi-GPU/8–12 GB VRAM & redesigned launcher

### Launcher & in-game overlay
- **Redesigned desktop launcher (`1280×720` centered 16:9):** unified dark interface with custom artwork backdrop, sliding segmented controls, uppercase display headings, Fluxer + Buy Me a Coffee links, and a skippable 2-second signature intro on startup.
- **New Tequila F9 performance HUD & pipeline progress card:** off-present glassmorphism F9 telemetry overlay and matching top pipeline compilation card.
- **F10 settings menu polish:** fixed 4K FPS drop and 2 Hz synchronous redraws while the menu is open, and paused DLSS Frame Generation while the F10 menu is visible to prevent UI smearing under FG 2×/3×.

### Visual & shadow fixes
- **Removed breakable-glass vanishing artifacts:** retired an unverified breakable-glass replacement shader that caused car windows and taillights to disappear at certain angles.
- **Transparency & reflections under DLSS SR/RR:** combined the title transparency mask into DLSS SR/RR to eliminate perforated glass flicker, and wired live pre-DLSS `mip_bias` sampler rewriting for sharper textures.
- **Artifacts, sky & TAA fixes:** resolved translucent rectangle artifacts on horizon/edges, ported native ray-tile sorting fixes to eliminate black sky squares even without shader replacements, fixed TAA2 full-tile flicker voting, and wired pre-UI hudless output for FSR Frame Generation.
- **Shadow & visual safety defaults:** added built-in clamps against broken `[untested]` toggles (screen-space shadow clipping, VRS 2×2 coarse shading artifacts, flickering tree tessellation, unclamped volumetric raymarch under DLSS, and RT shadow/foliage bounds) and cleaned up the **PS5 Pro preset** (including automatic medium texture streaming under 14 GiB VRAM).

### Performance, smoothness & multi-CPU threading
- **Restored Tequila 0.2 smoothness defaults:** hybrid P/E-core thread scheduling (`HybridAuto`), spin-then-yield lock contention handling, tuned thin command-list workers, and `LARP_SUBMIT_AHEAD` opt-in.
- **Smarter CPU scaling:** automatically expands recording workers to 8 on 16+ logical thread CPUs (with synchronized async-compute safety) while keeping 5 workers on 6-core CPUs, unified DirectStorage/mip pool sizing, and LP-E core exclusion.
- **Lower CPU overhead:** lock-free 64 KiB radix page table for shadow buffer lookups, fast-path skip in `card_before` when no card work is pending, one-shot post-warmup NVIDIA DXCache trim, and measured NVIDIA Wave32 native-f16 shader pairs.
- **Frame pacing & VSync:** fixed double frame-capping under Reflex, unified FSR FG / XeFG frame-cap handling, wired unfocused window FPS limiting, and added whole-refresh VSync support.

### VRAM (8–12 GB) & multi-GPU support
- **8–12 GB VRAM stability:** restored `100%` default draw distance (still configurable), stopped crediting texheap holes as free VRAM below 15 GiB, added bounded single-retry OOM commit give-back, refusal parking, tighter 8–10 GB streaming and bind-pool caps, copy-slab parity, and `< 9.5 GiB` Ray Reconstruction deferral under FG/recovery.
- **AMD & Intel Arc gating:** properly gated NVIDIA-only and Wave32 shader replacements, tune tables, and parallel BLAS/background-work paths by GPU vendor, added native AMD `LARP_ALIAS_TILED=1` opt-in, and added a `LARP_SHADER_REPLACE=0` kill switch.

### Stability & crash protection
- **Stability guards:** added freed child-entity null-vtable crash guard, record-set capacity truncation guard, always-on RT Ultra safety guards, and WDDM paging-stall watchdog lease.
- **Barrier & submission safety:** flushed pending enhanced barriers before indirect clamp and DLSS mask dispatches, kept experimental barrier/heap fast paths opt-in, and reset unsubmitted FSR-FG overlay upload flags cleanly.

### Credits
- Built on upstream **VK** (GPL-3.0-or-later) with selected fixes and guards adapted from **larp-more-better (LMB)** and community contributors. See [ATTRIBUTION.md](ATTRIBUTION.md) for details.

## v0.3.0 (2026-12-16) — smoother frame times, lower memory, DLSS FG cap fix

Full list of changes: `RELEASE_NOTES_FULL.md` (shipped next to this file in the release notes folder).

### Fixed
- **DLSS Frame Generation capped at 60 fps:** the Reflex frame limit (taken from the flip clock) applied to the *output* rate, so FG ×4 showed 60 fps from 15 rendered fps and ×3 from 20. The limit now stands down while DLSS FG is active, a limit given under FG is re-applied when FG turns off, and Reflex marker-based pacing is not used under FG (`crates/larp-gpu/src/reflex.rs`, `crates/larp-gpu/src/streamline.rs`).
- Foliage derivatives, split-lighting mirrors, water init, shadow atlas, Wave32 and several shader fixes; blue artifacts from pool heaps; RTV/DSV drop guard; dispatch size clamp (65535).

### Changed defaults
- **`LARP_KEEP_GRAPHICS_PIPELINES=drawn`** replaces `all` from v0.3.0-pre: pipelines are kept for the whole run once drawn; the others are released after compiling. `all` and `base` still work and keep extras only while RAM (`LARP_KEEP_MIN_FREE_MB`) and VRAM have room.
- Tiled pool heaps no longer keep a minimum reserve (`9948c3a`).
- Submission fast paths on: `SUBMIT_AHEAD`, `HEAP_DIRECT`, `OBJECT_DIRECT`, `TWIN_SCOPED`, `IA_DEDUP`.
- Idle trims: Card heaps after 12 s, two spare Upload heaps, compaction at 65 % with a 256 MiB cap (512 MiB kept above 10 GiB).
- CPU detile is the default; `SUBRENDER_WORKERS=auto`; quad variant waits are bounded (4 ms).

### Performance and memory (five work waves, W1–W5)
- Submission, streaming, memory, pacing and DirectStorage work; see the full notes for each change.
- `prepare-shaders` about 92–114 s instead of about 612 s, with a shader cache keyed on vendor, device and driver.
- DualSense: 16–32 ms less input lag, 250 Hz polling.
- Launcher: DLSS 5 NR, Reflex 2 Frame Warp, mip bias modes, prepare mode, `LARP_DATA_DIR`, About section with credits; the version shows 0.3.0.

### Measured
One machine: RTX 4080 16 GB, i9-12900K, native 4K, hardware RT, 150 % draw distance, no upscaler, no frame generation. Before = engine sync point `2c8612f`, after = `9948c3a`.
- Drive route: stutters 220 → 109; frame-time jitter 17.21 → 14.66 ms; **worst frame 55 → 98.9 ms (worse)**.
- Gunfight route: median 34.4 → 37.1 fps; 1 % lows 23.5 → 26.5; p95 jitter 13.97 → 5.64 ms; stutters 185 → 103; **0.1 % lows 19.5 → 17.6 (worse)**.
- Steady route: median 37.95 → 38.8 fps; VRAM 12,434 → 11,949 MiB; **1 % lows 33.4 → 30.3, 0.1 % lows 24.1 → 20.0, stutters 11 → 23 (worse)**.
- 0 crashes over 4 runs.

### Not measured
8–10 GB cards, ultrawide with DLSS/FG, DLSS 5 NR, Frame Warp, a physical DualSense and the interior flicker fixes were covered by unit tests only. The FG cap fix was checked in game on one machine.

## v0.3.0-pre (pre-0.3.0, 2026-12-15) — 150% draw distance, pipelines kept in RAM, recovered 0.2 fixes

**Pre-release.** Some issues are expected on this build; the next patches are already in progress. Details: `docs/TEQUILA_v0.3.0_REPORT.md`.
Many fixes first shipped in Tequila 0.2 have since been adopted by VK upstream; this version brings them back in through the upstream engine work, alongside Tequila's own changes.
No A/B comparison against Tequila 0.2.0 has been run on this exact build yet.

### New Tequila defaults
All of these were opt-in switches before; they are now on unless you turn them off.
- **Draw distance 150%** (`draw_scale`): the launcher and the engine default to 150%; `100%` is the title's own distance.
- **Compiled pipelines kept in RAM** (`LARP_KEEP_GRAPHICS_PIPELINES=all`), behind a free-RAM guard: retention pauses below **4 GiB** free (`LARP_KEEP_MIN_FREE_MB`, minimum 2048). `LARP_KEEP_GRAPHICS_PIPELINES=0` turns it off (recommended on 16 GB).
- **Quad shader variants waited for** instead of drawing the fallback (`LARP_QUAD_VARIANT_WAIT=0` restores the fallback).
- **Texture address cache** (`LARP_TEXTURE_AT_CACHE=0` turns it off).
- **Indirect headroom 1** (`LARP_INDIRECT_HEADROOM`, `0..=3`): twice the engine's indirect budget per list.
- **Thin-list quantum 1** (`LARP_THIN_QUANTUM`, `1..=64`) (`a6e2c8c`).
- No longer read by the engine (remove them from your scripts): `LARP_KEEP_WORLD_LOAD`, `LARP_KEEP_DRAWN_PIPELINES`, `LARP_PIPELINE_WAIT_MS`, `LARP_RR_KEEP_SR`.

### New in Tequila
- **Rain fix:** card-side padded SRV/CBV copies are synchronized with enhanced barriers (`e0555b4`, `688db7c`).
- **Mods manager:** `tequila-mods` CLI and a **Mods** tab in the launcher (`docs/mods.md`).
- **Mip streaming policy** (`7066fae`..`3bc5e11`).
- **Frame Warp** (experimental, adapted from tomk134's patch, `7006092`): **off by default**, `frame_warp = on` enables it, warp capped at 1.9°. It needs NVIDIA's `nvngx_latewarp.dll`, which Tequila does **not** ship (`docs/frame-warp.md`).
- `LARP_HEAP_DIRECT` is opt-in (off) (`66b6286`).
- Launcher: experimental engine options (`279de66`), sunset overlay palette (`f389f15`).
- Pipeline manifest: runtime-only variables no longer invalidate the cache (`d325618`).
- Diagnostics (opt-in): `LARP_CULL_TRACE`, `LARP_QUAD_PREWARM`.

### From upstream VK (including fixes that started in Tequila 0.2)
- Promoted resource bindings, ray tracing lifetime fixes, VRAM and memory work and the compute-list barrier fix (`4087c3d`).
  - Promoted tables (`LARP_PROMOTE_TABLE_SRVS`, `LARP_PROMOTE_SAMPLERS`, `LARP_PROMOTE_TABLE_UAVS`) are **on by default again, as upstream** (`0` turns each off). Tequila had turned them off (`c0f7983`); on our test machine that cost frame rate and 1% lows.
- `d351f25`:
  - the RTX 40 dark 16×16 tile fix (sun shaders on unpromoted bindings);
  - promoted-binding cache fixes;
  - on-demand translator priority;
  - faster BCPack and detile streaming;
  - audio and `shader-replace/` hardening.
  - Its per-core worker default caps Tequila's `auto` (8 on 16+ threads, 6 on 6-core CPUs).

### Kept from Tequila
- Frame pacing and workers.
- Sun tiles on by default and VK #1850 hair shadows.
- RT parallel builds and batch copies.
- DirectStorage prefetch, mip heap index, automatic mip cache.
- G-buffer preload and frame timing.
- The launcher, now with promoted-shader sidecars in `shader-replace/`.

### From the Tequila 0.2.0 waves branch (nerofrizzy, GPL-3.0, authors kept)
- **On:**
  - `LARP_LIST_TYPE_GUARD` (async compute 0x887A0001);
  - `LARP_POOL_PACK` / `LARP_UHD_PACK` (multi-order alias packing, R11G11B10 kept apart);
  - `LARP_OBJECT_DEDUP`;
  - `LARP_COMPACT_TABLES`;
  - `LARP_LEGACY_MUL_FAST`.
- **Off:** `LARP_FENCE_PATHS`, `LARP_PASS_METADATA`.

## v0.3.0 release candidate (2026-12-14, not published) — Whiskey selections, better 1% lows

Everything below is included in the v0.3.0-pre above, except where later upstream work replaced it.

Full engineering record, measurements and what was left out: `docs/TEQUILA_v0.3.0_REPORT.md`.

### Upstream
- **Upstream VK** engine changes merged into Tequila (`43b8031`), keeping Tequila's own fixes.
- More **upstream VK** engine changes merged (`e8b9775`): particle visibility, shader preparation, stability, Radeon fixes and the replay tools. Tequila's frame pacing, RT batch copies and indexed mip heap lookup are kept. Upstream's adoption of the Whiskey sun-tile fix replaces ours, **kept on by default** (upstream ships it opt-in).
- **VK PR #1850** (unmerged upstream): the shadow-mask sampling body stays wave-local on Wave32 for the three hair/shadow-mask passes (`6cd1ff5`, `LARP_LOCAL_WAVE_BODY=0` to disable).

### Selected from Whiskey (credits and original commit IDs kept)
- **16×16 squares in sunlight fixed:** sun tile pack overflow (Whiskey f0df676, `6acd1c6`, `LARP_SUN_TILE_PACK=0` to disable).
- **`LARP_SUBRENDER_WORKERS=auto`** now works end to end (launcher `8248f61`, engine `0c1b084`): 5 workers while the title's async compute runs, all 8 when it is off.
- **Updater journal** (Whiskey cbdcd0f, `d0347ef`): an interrupted update is rolled back on the next start.
- **Worker count:** profiles carried over from 0.2.0 (which saved 8 workers by default) move to Auto once when async compute is on, because 8 workers silently turned the game's async compute off (`cc06618`). Every launch with that combination is now flagged in the log.
- **Device-loss reports** (Whiskey f676dde, `80eeecd`): the launcher keeps the DXGI removal code and no longer guesses "out of VRAM" on 0xC0000409.
- **`LARP_PRELOAD_GBUFFER`** (Whiskey Cove, `009b5d4`), **opt-in**: preloads pipelines measured stalling first draws on camera cuts. On a fresh-cache traversal Tequila had no in-world first-draw stall to remove, so it stays off.
- Not taken: the Whiskey 0.1.1 translator/ABI block (63 default-on switches) — no significant gain on our machine and a worse tail.

### Correctness audit (BuildWatch)
- **Async compute barriers:** barriers on the game's async compute queue used the wrong layout numbers (inherited from upstream): resources could be handed over in the wrong state, or with access the layout forbids. Fixed against the SDK values, with a test (`bc0a224`).
- Release builds report incomplete frames: dropped draws (including two paths that were not counted), RT instances without a structure, waits a present passed unmet (`fdd591d`). All zero in the benchmark runs.
- The Frame Generation readout no longer estimates generated frames after a re-arm; only frames actually presented count.

### Settings
- **Hair:** the white translucent shell on hair comes from RT sun shadows at `medium` and above. Recommended `rt_directional_shadows=low` (with `rt_local_shadows=low`, `local_shadow_quality=high`).

### Measured on the release candidate (not re-measured on this pre-release) (RTX 4080 SUPER, i5-14600KF, 3440×1440, DLSS Q + RR + FG, RT sun `medium`, aligned ABBA, 2 runs each)
| Build | Mean FPS | p99 | 1% low |
|---|---:|---:|---:|
| VK (upstream) | 33.3 | 42.5 ms | 24.1 |
| **Tequila 0.3.0** | **33.6** | **35.3 ms** | **28.4** |
| Whiskey-based reference | 34.4 | 42.5 ms | 23.6 |

Means are within run-to-run spread; the gain is in the tail (smoother frame pacing).

### Tools
- `LARP_FRAME_TIMES=<file>` writes every present interval (`827511d`).

### Known issues
- Title assertion `0x80000003` at `+0x31f50` during startup and a DLSS-G crash at exit: also present on upstream VK.
- `rt_local_shadows` above `low` still shows 8×8 blocks around local lights (investigation paused).

---

## v0.2.0 (2026-12-12) — Maxed-Out Visuals, Grain-Free RT & Zero-Stutter Engine Overhaul

### Upstream Sync & Core Foundation
- Synced with the latest **VK** & `larp` engine improvements (which also integrated 15 of Tequila `v0.1.0`'s original patches upstream):
  - **GPU BC detiling**, **direct VRAM writes**, **warm manifest** fast restarts, and **DXIL shedding** (`v0.6.0`).
  - **Zoom / ADS stutter elimination** (`dstorage/inflate_cache.rs`, separated `MIP_VERSIONS` / `mips_changed` in `descriptor/stage.rs`, async residency `residency.rs`, `ownedslab::shadow_buffer`, `d3d12ma`, upload arena & heap growth tuning) (`v0.6.1`–`v0.6.2`).
  - **Usable startup menu during pipeline compilation** (`#756`/`#781`) and **16 px DLSS render-target alignment fix** eliminating reflection striping (`#807`) (`v0.6.3`).
  - Retired broken volumetric shader `6697dff15287e544.compute.dxil`, faster `prepare-shaders` (`#690`), live KBM binding reload, and `dstorage`/`texevents` hardening.

### Exclusive Tequila `v0.2.0` Visual Fidelity & Ray Tracing Fixes (Maxed-Out Visuals)
- **Eliminated 8 px grainy local RT shadow columns (`larp#3958`):** Fixed DXC `-O3` ballot sinking in all 4 local-shadow compute replacement shaders (`002e93a6cc2aa355`, `0e64f14fae060d04`, `96ccb14ef981fd85`, `dbdbf36298727135.compute.hlsl`), freshly compiled via DXC into `shader-replace/`.
- **Eliminated 16x16 NVIDIA Wave32 RT shadow blocks (`VK #468`):** Added `WaveWide` compiler pass in `larp-shader` (`by_hash/whole.rs`, `idle_lds_reads.rs`) for `2620618869072a85` and `eb9a057a81d18c42`.
- **Vectorized RT shadow ray traversal (`larp#3765`):** Vectorized `Load2/Load3/Load4`, hoisted `records`/`palette` shifts, and added `RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES` in `shaders/replace/trace_shadow_rays.hlsli`.
- **Fixed double `mip_bias` & startup texture sharpness (`VK #672`):** Removed duplicate `mip_bias` application in `sampler.rs`, added `stable` mode, and wired `mip_bias.rs` to read `dlss::render_ratio()` from the very first sampler at boot.

### Exclusive Tequila `v0.2.0` Stutter Elimination, CPU & Memory Optimizations
- **Zero-Hitch Cutscene & Fade Transitions (`rr.rs`, `dlss.rs`):**
  - Restored configurable **`LARP_RR_FRESH_FRAMES`** with a safe default of **`30`** (`1..=600`) so black-screen fades do not force spurious `RR -> SR -> RR` switches.
  - Fixed `prewarm_sr()` in `dlss.rs` to prewarm the DLSS SR feature on the **first** Ray Reconstruction feature creation (instead of only `dispatch == 1`), removing first-fallback transition hitches.
- **CPU Submission & RT Scheduling (`VK #669`, `VK #693`, `VK #641`, `VK #678`, `VK #695`):**
  - Zero-copy `O(N log N)` overlap tracking in `heapfeed.rs` and `outside_ranges` in `shadow.rs`.
  - Consolidated `Host::list_wait` to wait only on the highest compute fence; early relay stop + submission buffer reuse (`host.rs`).
  - Enabled **`LARP_THIN_LARGEST_FIRST=1`** (largest-first command-list scheduling) and **`LARP_RT_BATCH_COPIES=1`** (small RT mesh copy batching) by default (opt-out with `=0`), plus lazy RT compaction on compatible refits.
  - Target skipping & resolved G-buffer probe retirement (`dlss.rs`, `draw.rs`, `rr/gbuffer.rs`).
- **Pipeline Workers, Replay & Memory Safety (`VK #698`, `VK #670`, `VK #672`):**
  - Added `StoredShader` (`pipeline.rs`, `pipeline/created.rs`) for faster shared-shader replay.
  - Split worker condvars into `Work::Any / Requested / Parked` with atomic `set_worker_phase` (`pipeline/make.rs`).
  - Added **`LARP_KEEP_MIN_FREE_MB=2560`** with `+512 MiB` hysteresis so brief startup memory dips do not permanently disable RAM PSO retention (`94,442` PSOs kept, `0` in-game stalls).
  - Enabled **`LARP_MIP_HEAP_INDEX=1`** and **`LARP_DSTORAGE_PREFETCH=1`** (`dstorage/prefetch.rs`) by default (opt-out with `=0`), and tuned `inflate_cache.rs` default budget to **256 MiB** on 24–47 GB RAM systems (overridable via `LARP_INFLATE_CACHE_MB`).
  - Absolute frame deadlines in `frame.rs` (`LARP_SMOOTH_FRAME_PACING` & `LARP_RT_PARALLEL` kept strictly opt-in OFF).
- **Build & Verification:** Compiled in **Fat LTO `x86-64-v3` (AVX2, `codegen-units=1`)**; **`738 / 738` unit tests passing, 0 warnings**.

### Custom launcher (`tequila-launcher.exe v0.2.0`)
- Preserved the custom Bento glassmorphism UI, 3D chrome logo, isolated `app.tequila.launcher` profile, and 1-click GitHub auto-updater (`recompdev/tequila`).
- Added **`VRAM Mip Cache` (`keptMipsMb` / `LARP_KEPT_MIPS_MB`)** field in Settings and synced `settings.rs` with `v0.6.3`'s `ini_only()` schema handling (`frame_warp`).

---

## v0.1.0 (2026-12-11) — Initial Community Optimization Release (based on VK `v0.5.4`)

### Performance & Frametime Regularity
- **Hybrid CPU `<=12T` awareness (`effective_frame_threads()`):** Fixed MMCSS priority inversion, title priority cap (`+1`), `sendprep` splitting (`parts=2, min_weight=512`), and `shadow` worker scaling on Intel hybrid CPUs.
- **Automatic E-Core Offload (`LARP_BG_ECORES=1`):** Moved `dstorage` decompression workers and in-world pipeline compile workers onto E-cores.
- **Translator Priority & Anti-EcoQoS (`list/thin.rs`):** Boosted `larp-list-*` threads to `THREAD_PRIORITY_ABOVE_NORMAL` and cleared Windows 11 EcoQoS throttling.
- **Bounded `heapfeed::writers_done()` Spin-Yield:** Eliminated multi-hundred-millisecond priority-inversion freezes under Windows scheduling.
- **Cutscene Ray Reconstruction & Pipeline Retention Controls:** Added `LARP_RR_KEEP_SR=1`, `LARP_RR_FRESH_FRAMES=30`, `LARP_KEEP_GRAPHICS_PIPELINES=base`, `LARP_PIPELINE_BANNER=startup`, `LARP_IN_WORLD_PIPELINE_WORKERS`, and `LARP_HITCH_MS`.
- **Cherry-Picked Visual & FG Fixes from `v0.5.5`:** Red/orange smoke fix (`#222`), RR moire fix (`#242`), and two-frame DLSS-G re-arm (`#227`).
