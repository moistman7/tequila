//! Measure CPU entry into DXGI Present on a hidden direct swap chain. This is
//! a copy/submit microbenchmark, not displayed frame times or a game replay.
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{Common::*, *};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP};
use windows::core::{Interface, w};

use crate::render::mapper::Mapper;
use crate::render::pace::hold_to;
use crate::render::recorder::Lists;
use crate::render::submit::{Order, Submission, Word};
use crate::render::testgpu::Gpu;
use crate::render::textures::{Shape, Textures};

// VK v0.9.2 frame/cadence.rs (GPL-3.0-or-later). Compare the split deadline
// with Native's blocking FLIP on the same timer and at the same cap.
fn sample(split: bool, mut copy: impl FnMut(), mut present: impl FnMut(), intervals: &mut Vec<Duration>) {
    let period = Duration::from_secs(1) / 120;
    let mut peak = Duration::from_millis(4);
    let pace = crate::render::pace::Pace::new(|| Some(120), |_| 0);
    pace.set(16_667);
    let mut previous = Instant::now();
    let mut due = previous + period;
    for i in 0..2050 {
        let entry = if split {
            let reserve = (peak + Duration::from_micros(300)).clamp(Duration::from_millis(1), Duration::from_millis(6).min(period * 55 / 100));
            let release = due - reserve;
            hold_to(release);
            copy();
            let ready = Instant::now();
            if ready < due {
                hold_to(due);
            }
            let entry = Instant::now();
            present();
            peak = (ready - release).max(peak - peak / 500).min(Duration::from_micros(5700));
            // Retain the grid only for small wake jitter. Rebase on late work.
            let tolerance = (period * 3 / 100).min(Duration::from_micros(500));
            due = if ready <= due && entry <= due + tolerance { due } else { entry } + period;
            entry
        } else {
            assert!(pace.wait(2, u32::MAX, 0).0);
            copy();
            let entry = Instant::now();
            present();
            entry
        };
        if i >= 50 {
            intervals.push(entry - previous);
        }
        previous = entry;
    }
}

#[test]
#[ignore = "wall-clock D3D12 pacing measurement, run alone with --ignored --nocapture"]
fn capped_direct_present_intervals() {
    let gpu = Gpu::get().expect("D3D12 test device");
    if std::env::var("TEQUILA_D3D_DEBUG").as_deref() == Ok("1") {
        gpu.device.cast::<ID3D12InfoQueue>().expect("D3D12 debug layer");
    }
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: 1920,
        Height: 1080,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 3,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        ..Default::default()
    };
    // SAFETY: hidden window of a system class on this thread, kept until after the chain.
    let (window, swap) = unsafe {
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            1920,
            1080,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let swap: IDXGISwapChain3 = factory
            .CreateSwapChainForHwnd(&gpu.queue, window, &desc, None, None)
            .unwrap()
            .cast()
            .unwrap();
        (window, swap)
    };
    let picture = Textures::new(&gpu.device)
        .unwrap()
        .make(Shape {
            dimension: 3,
            width: desc.Width.into(),
            height: desc.Height,
            depth: 1,
            mips: 1,
            format: desc.Format.0 as u32,
            samples: 1,
            flags: 0,
        })
        .unwrap();
    let lists = Submission::new(&gpu.device, gpu.queue.clone(), Mapper::new(&gpu.device).unwrap()).unwrap();
    let done = Arc::<Word>::default();
    let mut n = 0;
    let mut copy = || {
        lists.land();
        let open = lists.open(false).unwrap();
        // SAFETY: the source and swap chain outlive all submissions. The borrowed
        // barrier references are consumed by ResourceBarrier before the buffer drops.
        unsafe {
            let buffer: ID3D12Resource = swap.GetBuffer(swap.GetCurrentBackBufferIndex()).unwrap();
            let change = |before, after| {
                let transition = D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(&buffer),
                    Subresource: 0,
                    StateBefore: before,
                    StateAfter: after,
                };
                open.list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(transition),
                    },
                    ..Default::default()
                }]);
            };
            change(D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST);
            open.list.CopyResource(&buffer, &picture.resource);
            change(D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT);
            open.list.Close().unwrap();
        }
        lists.go(0, vec![Order::Run(open)]);
        n += 1;
        lists.signal(0, &done, n);
    };
    let mut samples = [Vec::with_capacity(4000), Vec::with_capacity(4000)];
    for split in [false, true, true, false] {
        // SAFETY: the copy was submitted on the chain's queue and left its target in PRESENT.
        sample(
            split,
            &mut copy,
            || unsafe { swap.Present(0, DXGI_PRESENT(0)).ok().unwrap() },
            &mut samples[usize::from(split)],
        );
    }
    gpu.run(|_| {});
    lists.land();
    assert_eq!(done.now(), n);
    drop(swap);
    // SAFETY: our own window on the creating thread.
    unsafe { DestroyWindow(window) }.unwrap();
    assert_eq!(gpu.complaints(), Vec::<String>::new());
    for (split, mut times) in samples.into_iter().enumerate() {
        times.sort_unstable();
        let percentile = |p: usize| times[(times.len() * p).div_ceil(1000) - 1];
        eprintln!(
            "120 Hz split={split} n={} median={:?} p99={:?} p99.9={:?}",
            times.len(),
            percentile(500),
            percentile(990),
            percentile(999)
        );
    }
}
