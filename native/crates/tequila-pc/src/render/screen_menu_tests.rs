//! F10 while NVIDIA's Streamline shows pictures of its own, for a window nobody sees.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::super::super::fsrfg::tests::{fill, half};
use super::super::super::generate::{Copies, Inputs, tests::SAID_LARGE};
use super::super::super::warp::tests::test_view;
use super::super::super::{dlss, nvidia_files, reflex, unlock, work};
use super::*;

/// What lies over the pictures.
static MENU: Mutex<Vec<Arc<Pane>>> = Mutex::new(Vec::new());

/// The menu again and again, while the card has as much to do as in play: as large as ours, painted anew by a thread of its own, which has the card's
/// lists timed from then on, as the real one does. As [`streamline_makes_pictures_between_those_of_a_window`]: alone in its process, and only with
/// `TEQUILA_STREAMLINE=1`. `TEQUILA_F10_TIMES`: so often it is opened; `TEQUILA_F10_LOAD`: how much the card has to copy for a frame.
/// `TEQUILA_F10_WARP=1`: with Frame Warp. `LARP_FG_BACKEND=ngx`: with the pictures of [`generated`], for comparison.
#[test]
fn a_menu_opens_over_streamlines_pictures() {
    if std::env::var("TEQUILA_STREAMLINE").map_or(true, |v| v != "1") {
        return;
    }
    let number = |name: &str, or: u32| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(or);
    const SIZE: [u32; 2] = [1280, 720];
    const BYTES: u64 = 32 << 20;
    const AHEAD: u64 = 8;
    larp_core::logging::init();
    unlock::before_the_device();
    let gpu = Gpu::get().unwrap();
    streamline::init(&gpu.device);
    // (As the renderer does as it starts: without the clock no list is timed.)
    work::start(&gpu.device);
    let through_ngx = std::env::var("LARP_FG_BACKEND").is_ok_and(|v| v == "ngx");
    assert!(streamline::active() != through_ngx, "its line in the log says why");
    if !through_ngx {
        [None, Some("sl.common.dll"), Some("sl.pcl.dll")].into_iter().for_each(asks_us);
    }
    println!("{:?}; {:?}", dlss::prepare(&gpu.device, &nvidia_files::folders()), generate::offers());
    let (each, times, load) = (number("TEQUILA_STREAMLINE_EACH", 1), number("TEQUILA_F10_TIMES", 10), number("TEQUILA_F10_LOAD", 40));
    let textures = Arc::new(Textures::new(&gpu.device).unwrap());
    let (scene, over) = (0x1000usize, 0x2000usize);
    let _held = [scene, over].map(|object| {
        let tex = textures.of(object, &[3, 0, 0, 0, SIZE[0], 0, SIZE[1], 1 | 1 << 16, 28, 1, 0, 0, 5, 0]).unwrap();
        fill(&gpu, &tex.resource, DXGI_FORMAT_R8G8B8A8_UNORM, |x, _| if object == scene { 0xff00_0000 | x } else { 0 });
        tex
    });
    let copy = |format| super::super::super::passes::texture(&gpu.device, SIZE, format).unwrap();
    let made = || Arc::new(Copies::for_tests(copy(DXGI_FORMAT_R32_FLOAT), copy(DXGI_FORMAT_R16G16_FLOAT)));
    // (As in play, each frame's go into the same two textures.)
    let (engines, copies) = (made(), made());
    fill(&gpu, &engines.depth, DXGI_FORMAT_R32_FLOAT, |x, _| (0.1 + x as f32 / 4000.0).to_bits());
    fill(&gpu, &engines.vectors, DXGI_FORMAT_R16G16_FLOAT, |_, _| half(-4.0));
    let [from, to] = [(); 2].map(|()| committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, BYTES, D3D12_RESOURCE_FLAG_NONE));
    let screen = Screen::new(&gpu.device, gpu.queue.clone(), textures.clone(), Box::new(Never), behind, |_| lock(&MENU).clone()).unwrap();
    generate::ask_generator(Some(1));
    generate::ask(each);
    warp::ask(number("TEQUILA_F10_WARP", 0) == 1);
    assert_eq!(generate::wanted(), Ok(each));
    let window = behind(SIZE).unwrap();
    IN_FRONT.store(window, Relaxed);
    lock(&screen.0).inside = Some(SIZE);
    // SAFETY: a plain creation.
    let through: ID3D12Fence = unsafe { gpu.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    // The last frames' work is still under way when the next is sent.
    let lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList7)> = (0..AHEAD)
        .map(|_| {
            // SAFETY: plain creations; each list is closed, as it is after each use.
            unsafe {
                let a: ID3D12CommandAllocator = gpu.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                let l: ID3D12GraphicsCommandList = gpu.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None).unwrap();
                l.Close().unwrap();
                (a, l.cast().unwrap())
            }
        })
        .collect();
    let mut n = 0u64;
    let mut longest = std::time::Duration::ZERO;
    let mut complaints = Vec::new();
    // (Of what lies above.)
    gpu.complaints();
    let mut frames = |many: u32| {
        for _ in 0..many {
            n += 1;
            let (a, list) = &lists[(n % AHEAD) as usize];
            // SAFETY: a list the card is through with; what it uses outlives the screen, whose end waits for the queue, and that is waited for.
            unsafe {
                if n > AHEAD {
                    through.SetEventOnCompletion(n - AHEAD, Default::default()).unwrap();
                }
                a.Reset().unwrap();
                list.Reset(a, None).unwrap();
                (0..load).for_each(|_| list.CopyBufferRegion(&to, 0, &from, 0, BYTES));
                engines.copy_to(list, &copies);
                list.Close().unwrap();
                gpu.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
                gpu.queue.Signal(&through, n).unwrap();
            }
            reflex::tests::a_frame();
            let inputs = Inputs { copies: copies.clone(), moves: true, said: SAID_LARGE, view: Some(test_view([0.0; 3], 0.0, 0.0)), consumed: Default::default() };
            generate::recorded(1 << 42 | n, inputs);
            generate::ran(1 << 42 | n);
            let planes = [plane(&scene, 0), plane(&over, 0)];
            let began = Instant::now();
            // SAFETY: pictures of the test's, there for the call.
            unsafe { screen.show(2, planes.as_ptr()) };
            longest = longest.max(began.elapsed());
            work::frame();
            pumped();
            for said in gpu.complaints() {
                println!("frame {n}, menu {}: {said}", crate::panels::open());
                complaints.push(said);
            }
        }
        std::mem::take(&mut longest)
    };
    let told = || lock(&screen.0).chain.as_mut().unwrap().streamline.as_mut().map(Through::told);
    /// Set also when the test fails, or the painter would go on for good.
    struct Done<'a>(&'a AtomicBool);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.store(true, Relaxed);
        }
    }
    let done = AtomicBool::new(false);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            for i in 0u32.. {
                if done.load(Relaxed) {
                    return;
                }
                if crate::panels::open() {
                    // (Its figures are others once a second; here far more often.)
                    let size = [900, 560 + 8 * (i % 5)];
                    let pane = Arc::new(Pane { at: [40, 40], size, texels: vec![0xc010_1010 | i & 63; (size[0] * size[1]) as usize] });
                    work::share_on(&gpu.device, std::time::Duration::from_millis(16));
                    *lock(&MENU) = vec![pane];
                } else {
                    lock(&MENU).clear();
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        });
        let _done = Done(&done);
        while !streamline::settled(true) {
            frames(1);
        }
        println!("without a menu a frame is shown in {:?} at the most", frames(60));
        println!("{:?}", told());
        for i in 0..times {
            crate::panels::pretend(true);
            let menu = frames(20 + i % 7);
            crate::panels::pretend(false);
            let play = frames(30 + i % 5);
            // SAFETY: a plain question.
            unsafe { gpu.device.GetDeviceRemovedReason() }.unwrap_or_else(|e| panic!("the card went when the menu was opened for the {}. time: {e}", i + 1));
            let seen = told();
            println!("menu {i}: {menu:?}, play {play:?} at the most; {seen:?}");
            assert_eq!(seen.is_none(), through_ngx, "whose the window is");
            if let Some([on, shown, alone, status, _, _]) = seen {
                assert!(on > 0 && shown > on && alone >= 20 && status == 0, "{on} {shown} {alone} {status:#x}");
            }
        }
    });
    warp::ask(false);
    generate::ask(0);
    generate::ask_generator(None);
    let whys = format!("{:?}", lock(&screen.0).whys);
    // (Our thread for generated pictures may have the last of it, for half a second.)
    let last = Arc::downgrade(&screen.0);
    drop(screen);
    while last.strong_count() > 0 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(whys, "{}");
    complaints.extend(gpu.complaints());
    assert!(complaints.is_empty(), "{} complaints, the first: {}", complaints.len(), complaints[0]);
}
