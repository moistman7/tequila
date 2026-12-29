//! AMD's two programs on the card: a step gets steeper, a plain picture stays as it is.
use windows::Win32::Graphics::Dxgi::Common::*;

use super::super::testgpu::{Gpu, committed};
use super::*;

const SIZE: [u32; 2] = [32, 16];
const PITCH: u32 = 256;

#[test]
fn a_step_gets_steeper_and_a_plain_picture_stays() {
    let Some(gpu) = Gpu::get() else { return };
    // (0.25, 0.5 and 1 as halves; a step in the middle of the upper rows, all the same in the lower ones.)
    let (low, high, one) = (0x3400u16, 0x3800u16, 0x3C00u16);
    let mut all = Vec::new();
    for n in [0, 1, 2, 3, TILE] {
        let constants = constants(if n == 2 || n == 3 { Kind::Cas } else { Kind::Rcas }, 1.0, SIZE, n % 2 == 1);
        let at = made(&gpu, PROGRAMS[n], &constants, |x, y| {
            let v = if y < 8 && x >= 16 { high } else { low };
            [v, v, v, one]
        });
        // (Halves above nought are in the order of their bits; the last of them may differ by the way through [0, 1].)
        assert!(at(15, 4) + 8 < low && at(16, 4) > high + 8, "program {n}: {:#x} {:#x}", at(15, 4), at(16, 4));
        assert!(at(4, 12).abs_diff(low) <= 2 && at(24, 4).abs_diff(high) <= 2, "program {n}: {:#x} {:#x}", at(4, 12), at(24, 4));
        // (Only the picture itself: what lies past its 32 pixels in a row is nobody's.)
        all.push((0..SIZE[1]).flat_map(|y| (0..SIZE[0]).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect::<Vec<_>>());
    }
    // RCAS for light makes the same picture whether each pixel reads its neighbours or the group reads them once.
    assert_eq!(all[1], all[4]);
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}

/// What a program makes of a picture of halves, `[red, green, blue, alpha]` by the place.
fn made(gpu: &Gpu, code: &[u8], constants: &[u32], picture: impl Fn(u32, u32) -> [u16; 4]) -> impl Fn(u32, u32) -> u16 {
    let places = (0..SIZE[1]).flat_map(|y| (0..PITCH / 8).map(move |x| [x, y]));
    let bytes: Vec<u8> = places.flat_map(|[x, y]| picture(x, y)).flat_map(u16::to_le_bytes).collect();
    let upload = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, bytes.len() as u64, D3D12_RESOURCE_FLAG_NONE);
    gpu.write_buffer(&upload, 0, &bytes);
    const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
    let [from, to] = [(); 2].map(|_| texture(&gpu.device, SIZE, FORMAT).unwrap());
    gpu.copy_rows(&from, &upload, FORMAT, SIZE, PITCH, true);
    let mut pass = Pass::new(&gpu.device, code, constants.len() as u32, 1, 1).unwrap();
    gpu.run(|l| {
        turn(l, &from, Is::Home, Is::Read);
        turn(l, &to, Is::Home, Is::Written);
        pass.run(&gpu.device, l, constants, &[Some((&from, FORMAT))], &[(&to, FORMAT)], SIZE.map(|s| s.div_ceil(8)));
        turn(l, &from, Is::Read, Is::Home);
        turn(l, &to, Is::Written, Is::Home);
    });
    let back = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, bytes.len() as u64, D3D12_RESOURCE_FLAG_NONE);
    gpu.copy_rows(&to, &back, FORMAT, SIZE, PITCH, false);
    let got = gpu.read_buffer(&back, 0, bytes.len() as u64);
    move |x, y| {
        let i = (y * PITCH + 8 * x) as usize;
        u16::from_le_bytes([got[i], got[i + 1]])
    }
}

/// 1 as a half.
const ONE: u16 = 0x3C00;

/// One pixel of light 2, 4 or 16 among some of 0.5 or 1: brighter afterwards, but not twice as bright.
#[test]
fn a_bright_pixel_does_not_become_a_white_dot() {
    let Some(gpu) = Gpu::get() else { return };
    for (n, kind) in [(1, Kind::Rcas), (3, Kind::Cas)] {
        for strength in [0.2, 0.5, 1.0] {
            let constants = constants(kind, strength, SIZE, true);
            for around in [0x3800, ONE] {
                // (Twice as much is one more in a half's exponent.)
                let bright = [0x4000u16, 0x4400, 0x4C00];
                let at = made(&gpu, PROGRAMS[n], &constants, |x, y| {
                    let v = if y == 8 && x % 8 == 4 { bright[(x as usize / 8) % 3] } else { around };
                    [v, v, v, ONE]
                });
                for (i, was) in bright.into_iter().enumerate() {
                    let is = at(8 * i as u32 + 4, 8);
                    assert!(is > was && is < was + 0x400, "{kind:?} at {strength}: {was:#x} became {is:#x}");
                }
            }
        }
    }
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}

/// Even a much brighter diagonal cannot raise the bound of the five colour taps.
#[test]
fn hdr_cas_keeps_diagonal_light_out_of_the_highlight_limit() {
    let Some(gpu) = Gpu::get() else { return };
    let constants = constants(Kind::Cas, 1.0, SIZE, true);
    let at = made(&gpu, PROGRAMS[3], &constants, |x, y| {
        let v = match (x, y) {
            (8, 8) => ONE,
            (7, 7) => 0x4c00, // 16
            _ => 0x3400, // 0.25
        };
        [v, v, v, ONE]
    });
    assert!(at(8, 8) > ONE && at(8, 8) <= 0x3eab, "HDR CAS peak {:#x}", at(8, 8));
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}

/// Compile the Native source and the Classic reference with Windows' HLSL compiler.
fn compiled(hdr: bool, cas: bool, tile: bool, native: bool) -> Vec<u8> {
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::core::s;
    let file = include_str!("../../../../../crates/larp-gpu/src/sharpen.rs").replace("\r\n", "\n");
    let body = file.split_once("const SHADER_BODY: &str = r#\"").unwrap().1.split_once("\"#;").unwrap().0;
    let body = if native { include_str!("../../shaders/sharpen.hlsl") } else { body };
    let text = format!("#define SHARPEN_HDR {}\n#define SHARPEN_CAS {}\n#define SHARPEN_RCAS_TILE {}\n{body}", u8::from(hdr), u8::from(cas), u8::from(tile));
    let mut code = None;
    // SAFETY: the text lives through the call, and what it makes is ours.
    unsafe {
        D3DCompile(text.as_ptr().cast(), text.len(), s!("larp"), None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None).unwrap();
        let code = code.unwrap();
        std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize()).to_vec()
    }
}

/// The reference is already rounded to FP16. Only highlights over the five-tap
/// limit may differ, and all three channels must be scaled by the same factor.
fn check_hdr_cas(input: &[u8], native: &[u16], classic: &[u16], [w, h]: [u32; 2]) {
    // The test generates only nonnegative, finite halves.
    let half = |v: u16| {
        let (e, m) = (i32::from(v >> 10), f32::from(v & 1023));
        if e == 0 { m * 2f32.powi(-24) } else { (1024.0 + m) * 2f32.powi(e - 25) }
    };
    let peak = |x, y| {
        let first = (8 * (y * w + x)) as usize;
        let rgb = &input[first..first + 6];
        rgb.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).max().unwrap()
    };
    for (i, (now, was)) in native.chunks_exact(4).zip(classic.chunks_exact(4)).enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let cross = [
            peak(x, y), peak(x.saturating_sub(1), y), peak((x + 1).min(w - 1), y),
            peak(x, y.saturating_sub(1)), peak(x, (y + 1).min(h - 1)),
        ];
        let limit = half(*cross.iter().max().unwrap()) * (5.0 / 3.0);
        let before = half(*was[..3].iter().max().unwrap());
        if before <= limit {
            assert_eq!(now, was, "unaffected CAS pixel at {x},{y}");
            continue;
        }
        assert_eq!(now[3], was[3]);
        for c in 0..3 {
            let expected = half(was[c]) * (limit / before);
            // Rounding of both FP16 samples and the reference peak.
            let tolerance = expected * 0.0015 + 2f32.powi(-24);
            assert!((half(now[c]) - expected).abs() <= tolerance, "CAS at {x},{y} channel {c}: {now:?} from {was:?}");
        }
    }
}

/// Compare with Classic on noise, slopes and hard edges, dark and bright.
#[test]
fn the_picture_is_the_classic_versions() {
    let Some(gpu) = Gpu::get() else { return };
    let (size, pitch) = ([256u32, 128], 256 * 8);
    let format = DXGI_FORMAT_R16G16B16A16_FLOAT;
    for (n, kind, hdr) in [(0, Kind::Rcas, false), (1, Kind::Rcas, true), (TILE, Kind::Rcas, true), (2, Kind::Cas, false), (3, Kind::Cas, true)] {
        let mut state = 0x9E37_79B9u32;
        let mut bytes = Vec::new();
        for y in 0..size[1] {
            for x in 0..size[0] {
                for channel in 0..4u32 {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    // Halves above nought by their bits: up to 1, and for light up to 8.
                    let (most, noise) = (if hdr { 0x4800 } else { 0x3C00 }, state >> 16);
                    let half = match (channel, y / 32) {
                        (3, _) => 0x3C00,
                        (_, 0) => noise % most,
                        (_, 1) => most * x / size[0],
                        (_, 2) => if (x / 5 + y / 3 + channel) % 2 == 0 { most } else { 0x2000 },
                        _ => most * (x + y) / 512 + noise % 64,
                    };
                    bytes.extend_from_slice(&(half as u16).to_le_bytes());
                }
            }
        }
        let upload = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, bytes.len() as u64, D3D12_RESOURCE_FLAG_NONE);
        gpu.write_buffer(&upload, 0, &bytes);
        let [from, to] = [(); 2].map(|_| texture(&gpu.device, size, format).unwrap());
        gpu.copy_rows(&from, &upload, format, size, pitch, true);
        let [classic, native] = [false, true].map(|ours| compiled(hdr, kind == Kind::Cas, n == TILE, ours));
        for strength in [0.2, 0.5, 1.0] {
            let made = [PROGRAMS[n], &classic, &native].map(|program| {
                let mut pass = Pass::new(&gpu.device, program, 4, 1, 1).unwrap();
                gpu.run(|l| {
                    turn(l, &from, Is::Home, Is::Read);
                    turn(l, &to, Is::Home, Is::Written);
                    pass.run(&gpu.device, l, &constants(kind, strength, size, hdr), &[Some((&from, format))], &[(&to, format)], size.map(|s| s.div_ceil(8)));
                    turn(l, &from, Is::Read, Is::Home);
                    turn(l, &to, Is::Written, Is::Home);
                });
                let back = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, bytes.len() as u64, D3D12_RESOURCE_FLAG_NONE);
                gpu.copy_rows(&to, &back, format, size, pitch, false);
                gpu.read_buffer(&back, 0, bytes.len() as u64).chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()
            });
            assert!(made[0] == made[2], "the embedded shader and Native source disagree for {kind:?} hdr={hdr} strength={strength}");
            let apart = made[0].iter().zip(&made[1]).map(|(a, b)| a.abs_diff(*b));
            let (most, many) = (apart.clone().max().unwrap(), apart.filter(|&d| d != 0).count());
            let changed = made[0].iter().zip(bytes.chunks_exact(2)).filter(|(a, b)| a.to_le_bytes() != **b).count();
            println!("{kind:?} program {n} hdr={hdr} strength={strength}: {many} of {} numbers differ, by {most} steps of a half at the most; {changed} were changed by it", made[0].len());
            assert!(changed > made[0].len() / 4, "it does something");
            if kind == Kind::Cas && hdr {
                check_hdr_cas(&bytes, &made[0], &made[1], size);
            } else {
                assert_eq!(many, 0, "{kind:?} hdr={hdr} strength={strength}: up to {most} steps");
            }
        }
    }
}

#[test]
fn a_strength_is_what_each_program_takes_for_it() {
    assert_eq!([Kind::Rcas, Kind::Cas].map(|kind| constants(kind, 0.5, SIZE, false)), [(); 2].map(|_| vec![32, 16, 0.5f32.to_bits(), 0]));
    assert_eq!([(Kind::Rcas, true, true), (Kind::Rcas, false, true), (Kind::Cas, true, true), (Kind::Rcas, true, false)].map(|(k, h, t)| which(k, h, t)), [TILE, 0, 3, 1]);
    let nis = of_nis(0.5, SIZE, false);
    assert_eq!((f32::from_bits(nis[8]), &nis[18..]), (0.4, &[0, 0, 32, 16, 0, 0, 31, 15, 0, 0][..]));
}

/// A separate software device, and local sharpening state, so no driver runtime or player settings are required.
fn sharpening_test_gpu() -> Option<Gpu> {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_1;
    use windows::Win32::Graphics::Dxgi::*;
    // SAFETY: plain creations on a software adapter.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let adapter: IDXGIAdapter1 = factory.EnumWarpAdapter().ok()?;
        let description = adapter.GetDesc1().ok()?;
        assert_ne!(description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32, 0);
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_1, &mut device).ok()?;
        let device = device?;
        let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
        println!("synthetic sharpening test adapter: WARP (vendor {:04x})", description.VendorId);
        Some(Gpu { device, queue })
    }
}

/// Simulate a successful producer with a compute dispatch to the same target selection as DLSS.
/// All transitions and sharpening use the real renderer; the producer does not need NGX.
fn sharpening_picture(gpu: &Gpu, all: &mut All, choice: Choice, success: bool, changed: Option<Choice>) -> ([u16; 2], bool) {
    const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
    let (from, out) = (texture(&gpu.device, SIZE, FORMAT).unwrap(), texture(&gpu.device, SIZE, FORMAT).unwrap());
    let bytes = |v: u16| {
        (0..SIZE[0] * SIZE[1]).flat_map(|_| [v, v, v, ONE]).flat_map(u16::to_le_bytes).collect::<Vec<_>>()
    };
    let staging = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, u64::from(PITCH * SIZE[1]), D3D12_RESOURCE_FLAG_NONE);
    gpu.write_buffer(&staging, 0, &bytes(0x3400)); // An unmistakable old frame.
    gpu.copy_rows(&out, &staging, FORMAT, SIZE, PITCH, true);
    gpu.write_buffer(&staging, 0, &bytes(0x3800));
    gpu.copy_rows(&from, &staging, FORMAT, SIZE, PITCH, true);
    let mut writer = Pass::new(&gpu.device, PROGRAMS[1], 4, 1, 1).unwrap();
    let prepared = all.between(&gpu.device, FORMAT, SIZE, choice);
    let between = prepared.as_ref().map(|p| &p.texture);
    let target = between.unwrap_or(&out);
    if let Some(changed) = changed {
        let p = prepared.as_ref().expect("the first pass was prepared");
        assert_eq!((p.choice.kind, p.choice.strength, p.choice.hdr, p.choice.program), (choice.kind, choice.strength, choice.hdr, choice.program));
        FAIL_NEXT_PASS.set(true);
        assert!(all.between(&gpu.device, FORMAT, SIZE, changed).is_none());
        assert!(all.broken);
        assert!(all.left.iter().any(|(_, t)| t == &p.texture));
    }
    gpu.run(|list| {
        turn_pair(list, [Some(&out), between], Is::Home, Is::Written);
        if success {
            turn(list, &from, Is::Home, Is::Read);
            writer.run(&gpu.device, list, &constants(Kind::Rcas, 0.2, SIZE, true), &[Some((&from, FORMAT))], &[(target, FORMAT)], SIZE.map(|n| n.div_ceil(8)));
            turn(list, &from, Is::Read, Is::Home);
        }
        finish_with(list, prepared.as_ref(), &out, success, |p| all.sharpen(&gpu.device, list, p, &out));
    });
    gpu.copy_rows(&out, &staging, FORMAT, SIZE, PITCH, false);
    let got = gpu.read_buffer(&staging, 0, u64::from(PITCH * SIZE[1]));
    let red = got.chunks_exact(8).map(|b| u16::from_le_bytes([b[0], b[1]]));
    ([red.clone().min().unwrap(), red.max().unwrap()], target == &out)
}

#[test]
fn sharpening_pass_failure_leaves_the_successful_picture_in_the_real_output() {
    let Some(gpu) = sharpening_test_gpu() else { eprintln!("skipped: no D3D12 WARP device for sharpening"); return };
    let mut all = All::default();
    let choice = Choice { kind: Kind::Rcas, strength: 0.2, hdr: true, program: 1 };
    FAIL_NEXT_PASS.set(true);
    let (pixels, direct) = sharpening_picture(&gpu, &mut all, choice, true, None);
    assert!(pixels.iter().all(|v| v.abs_diff(0x3800) <= 2), "the new frame must reach the real output: {pixels:x?}");
    assert!(direct, "do not divert to an intermediate when sharpening cannot be prepared");
    assert!(all.broken);
    assert!(!FAIL_NEXT_PASS.replace(false), "the injected failure was reached");
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}

#[test]
fn sharpening_success_and_disabled_sharpening_both_write_the_picture() {
    let Some(gpu) = sharpening_test_gpu() else { eprintln!("skipped: no D3D12 WARP device for sharpening"); return };
    let mut all = All::default();
    let choice = Choice { kind: Kind::Rcas, strength: 0.2, hdr: true, program: 1 };
    let (pixels, direct) = sharpening_picture(&gpu, &mut all, choice, true, None);
    assert!(pixels.iter().all(|v| v.abs_diff(0x3800) <= 2), "{pixels:x?}");
    assert!(!direct && all.passes[1].is_some());
    let (pixels, direct) = sharpening_picture(&gpu, &mut all, Choice { strength: 0.0, ..choice }, true, None);
    assert!(pixels.iter().all(|v| v.abs_diff(0x3800) <= 2), "{pixels:x?}");
    assert!(direct && all.between.is_none());
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}

#[test]
fn sharpening_does_not_publish_a_failed_producer() {
    let Some(gpu) = sharpening_test_gpu() else { eprintln!("skipped: no D3D12 WARP device for sharpening"); return };
    let mut all = All::default();
    let choice = Choice { kind: Kind::Rcas, strength: 0.2, hdr: true, program: 1 };
    let (pixels, direct) = sharpening_picture(&gpu, &mut all, choice, false, None);
    assert_eq!(pixels, [0x3400; 2]);
    assert!(!direct);
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}

#[test]
fn sharpening_a_prepared_picture_survives_a_later_variant_failure() {
    let Some(gpu) = sharpening_test_gpu() else { eprintln!("skipped: no D3D12 WARP device for sharpening"); return };
    let mut all = All::default();
    let choice = Choice { kind: Kind::Rcas, strength: 0.2, hdr: true, program: 1 };
    let changed = Choice { kind: Kind::Cas, strength: 0.7, hdr: true, program: 3 };
    let (pixels, direct) = sharpening_picture(&gpu, &mut all, choice, true, Some(changed));
    assert!(pixels.iter().all(|v| v.abs_diff(0x3800) <= 2), "{pixels:x?}");
    assert!(!direct && all.said == Some(1) && all.passes[3].is_none());
    assert!(!FAIL_NEXT_PASS.replace(false), "the other variant failed before selection");
    let (pixels, direct) = sharpening_picture(&gpu, &mut all, choice, true, None);
    assert!(pixels.iter().all(|v| v.abs_diff(0x3800) <= 2) && direct, "{pixels:x?}");
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}
