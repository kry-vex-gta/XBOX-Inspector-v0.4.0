//! A bounded native HWND proof. The back buffer is drawn into directly, copied
//! for validation, transitioned back to PRESENT, and submitted to DXGI.

use super::*;
use windows::core::{w, IUnknown, Interface};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const BUFFERS: u32 = 2;
const SYNC_INTERVAL: u32 = 1;
const STATE_PRESENT: u32 = 0;
const MAX_SIDE: u32 = 1024;
const STEP_KEY: usize = b'D' as usize;
const POSE_STEP: u32 = 24;

#[derive(Debug)]
pub struct KeyEvent {
    pub frame: u32,
    pub message_time_ms: u32,
    pub down: bool,
    pub repeat: bool,
    pub focused: bool,
    pub applied: bool,
}

#[derive(Default)]
struct Keyboard {
    pressed: bool,
    offset: u32,
    events: Vec<KeyEvent>,
}

impl Keyboard {
    fn key(&mut self, frame: u32, message_time_ms: u32, down: bool, repeat: bool, focused: bool) {
        let applied = focused && down && !repeat && !self.pressed;
        if applied {
            self.offset = self.offset.wrapping_add(POSE_STEP);
        }
        self.pressed = focused && down;
        self.events.push(KeyEvent {
            frame,
            message_time_ms,
            down,
            repeat,
            focused,
            applied,
        });
    }
}

#[derive(Debug)]
pub struct WindowFrame {
    pub index: u32,
    pub pose_index: u32,
    pub width: u32,
    pub height: u32,
    pub buffer_index: u32,
    pub draws: u32,
    pub triangles: u32,
    pub present_hresult: i32,
    pub present_at_ms: f64,
    pub cpu_ms: f64,
    pub gpu_ms: f64,
    pub image: Vec<u8>,
}

#[derive(Debug)]
pub struct WindowRun {
    pub frames: Vec<WindowFrame>,
    pub resize_count: u32,
    pub buffer_count: u32,
    pub sync_interval: u32,
    pub tearing_allowed: bool,
    pub format: &'static str,
    pub key_events: Vec<KeyEvent>,
}

fn checked<T>(what: &str, result: windows::core::Result<T>) -> Result<T> {
    result.map_err(|error| {
        UeeError::ResourceUnavailable(format!(
            "{what} failed: HRESULT 0x{:08X}: {error}",
            error.code().0 as u32,
        ))
    })
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

impl Window {
    fn open(width: u32, height: u32) -> Result<Self> {
        // A built-in window class suffices; only this thread pumps this HWND.
        let hwnd = unsafe {
            checked(
                "CreateWindowExW",
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("XBOX-Inspector — UEE depth proof"),
                    WS_OVERLAPPEDWINDOW,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    width as i32,
                    height as i32,
                    None,
                    None,
                    None,
                    None,
                ),
            )?
        };
        let win = Self(hwnd);
        win.set_client_size(width, height)?;
        unsafe {
            let _ = ShowWindow(win.0, SW_SHOWNORMAL);
        }
        Ok(win)
    }

    fn set_client_size(&self, width: u32, height: u32) -> Result<()> {
        let mut rect = RECT {
            right: width as i32,
            bottom: height as i32,
            ..Default::default()
        };
        unsafe {
            checked(
                "AdjustWindowRectEx",
                AdjustWindowRectEx(&mut rect, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0)),
            )?;
            checked(
                "SetWindowPos",
                SetWindowPos(
                    self.0,
                    None,
                    0,
                    0,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                ),
            )
        }
    }

    fn size(&self) -> Result<(u32, u32)> {
        let mut rect = RECT::default();
        unsafe {
            checked("GetClientRect", GetClientRect(self.0, &mut rect))?;
        }
        let (w, h) = (
            (rect.right - rect.left) as u32,
            (rect.bottom - rect.top) as u32,
        );
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return Err(UeeError::InvalidState(format!(
                "proof window client size out of bounds: {w}x{h}"
            )));
        }
        Ok((w, h))
    }

    fn pump(&self, frame: u32, mut keyboard: Option<&mut Keyboard>) -> Result<()> {
        let mut msg = MSG::default();
        unsafe {
            if let Some(state) = keyboard.as_deref_mut() {
                if GetForegroundWindow() != self.0 {
                    state.pressed = false;
                }
            }
            for _ in 0..64 {
                if !PeekMessageW(&mut msg, Some(self.0), 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                if matches!(msg.message, WM_CLOSE | WM_QUIT) {
                    return Err(UeeError::InvalidState(
                        "proof window closed before completion".into(),
                    ));
                }
                if msg.wParam.0 == STEP_KEY && matches!(msg.message, WM_KEYDOWN | WM_KEYUP) {
                    if let Some(state) = keyboard.as_deref_mut() {
                        state.key(
                            frame,
                            msg.time,
                            msg.message == WM_KEYDOWN,
                            msg.lParam.0 & (1 << 30) != 0,
                            GetForegroundWindow() == self.0,
                        );
                        continue;
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if IsIconic(self.0).as_bool() {
                return Err(UeeError::InvalidState(
                    "proof window minimized before completion".into(),
                ));
            }
        }
        Ok(())
    }

    fn post_step(&self, down: bool, previously_down: bool) -> Result<()> {
        let mut flags = 1 | (0x20 << 16); // Repeat count 1; D key scan code.
        if previously_down {
            flags |= 1 << 30;
        }
        if !down {
            flags |= 1 << 31;
        }
        unsafe {
            checked(
                "PostMessageW(proof HWND only)",
                PostMessageW(
                    Some(self.0),
                    if down { WM_KEYDOWN } else { WM_KEYUP },
                    WPARAM(STEP_KEY),
                    LPARAM(flags),
                ),
            )
        }
    }
}

struct WindowBuffer {
    target: Com,
    rtv: usize,
}

struct Targets {
    frames: Vec<WindowBuffer>,
    /// The one frame lifecycle object, shared with the offscreen path.
    frame: crate::frame::FrameContext,
    _rtv_heap: Com,
    depth: (Com, Com, usize),
    readback: Com,
    timestamps: Com,
    queries: Com,
    row_pitch: u32,
}

impl Targets {
    fn new(gpu: &Gpu, swap: &IDXGISwapChain3, (w, h): (u32, u32)) -> Result<Self> {
        let row_pitch = (w * 4).div_ceil(256) * 256;
        let buf = |width| ResourceDesc {
            dim: 1,
            align: 0,
            width,
            height: 1,
            depth: 1,
            mips: 1,
            format: 0,
            sample: SampleDesc {
                count: 1,
                quality: 0,
            },
            layout: 1,
            flags: 0,
        };
        let readback =
            gpu.committed(3, &buf(row_pitch as u64 * h as u64), STATE_COPY_DEST, None)?;
        let timestamps = gpu.committed(3, &buf(16), STATE_COPY_DEST, None)?;
        let depth = gpu.depth_target(w, h)?;
        let mut frames = Vec::with_capacity(BUFFERS as usize);
        unsafe {
            let mut queries = out();
            let create_queries: unsafe extern "system" fn(
                P,
                *const QueryHeapDesc,
                *const GUID,
                *mut P,
            ) -> HRESULT = gpu.device.f(39);
            hr(
                "CreateQueryHeap(window timestamps)",
                create_queries(
                    gpu.device.raw(),
                    &QueryHeapDesc {
                        ty: 1,
                        count: 2,
                        node: 0,
                    },
                    &IID_ID3D12QueryHeap,
                    &mut queries,
                ),
            )?;
            let queries = Com(queries);
            let mut heap = out();
            let create_heap: unsafe extern "system" fn(
                P,
                *const DescHeapDesc,
                *const GUID,
                *mut P,
            ) -> HRESULT = gpu.device.f(14);
            hr(
                "CreateDescriptorHeap(window RTVs)",
                create_heap(
                    gpu.device.raw(),
                    &DescHeapDesc {
                        ty: 2,
                        num: BUFFERS,
                        flags: 0,
                        node: 0,
                    },
                    &IID_ID3D12DescriptorHeap,
                    &mut heap,
                ),
            )?;
            let heap = Com(heap);
            let mut first = 0;
            let start: unsafe extern "system" fn(P, *mut usize) -> *mut usize = heap.f(9);
            start(heap.raw(), &mut first);
            let inc: unsafe extern "system" fn(P, u32) -> u32 = gpu.device.f(15);
            let stride = inc(gpu.device.raw(), 2) as usize;
            let view: unsafe extern "system" fn(P, P, P, usize) = gpu.device.f(20);
            for index in 0..BUFFERS {
                let target: ID3D12Resource =
                    checked("IDXGISwapChain::GetBuffer", swap.GetBuffer(index))?;
                let desc = target.GetDesc();
                if desc.Width != w as u64
                    || desc.Height != h
                    || desc.Format != DXGI_FORMAT_R8G8B8A8_UNORM
                {
                    return Err(UeeError::InvalidState(
                        "unexpected swap-chain buffer dimensions or format".into(),
                    ));
                }
                let target = Com(target.into_raw());
                let rtv = first + index as usize * stride;
                view(gpu.device.raw(), target.raw(), out(), rtv);
                frames.push(WindowBuffer { target, rtv });
            }
            let frame = crate::frame::FrameContext::new(gpu.device(), BUFFERS)?;
            Ok(Self {
                frames,
                frame,
                _rtv_heap: heap,
                depth,
                readback,
                timestamps,
                queries,
                row_pitch,
            })
        }
    }

    fn submit(&mut self, gpu: &Gpu, (w, h): (u32, u32), pose: u32, index: u32) -> Result<bool> {
        let (target, rtv) = {
            let ctx = self.frames.get(index as usize).ok_or_else(|| {
                UeeError::InvalidState("invalid current back-buffer index".into())
            })?;
            (ctx.target.raw(), ctx.rtv)
        };
        let device = gpu.device().raw();
        let (pso, verts, inst) = gpu.scene_pipeline(Scene::DepthCube, DepthMode::Test);
        let drew;
        unsafe {
            let l = self.frame.begin(&gpu.queue, pso, &mut |m| {
                crate::gpu::device_error_raw(device, m)
            })?;
            let list = self.frame.list_com();
            let query: unsafe extern "system" fn(P, P, u32, u32) = list.f(53);
            query(l, self.queries.raw(), 2, 0);
            let barrier: unsafe extern "system" fn(P, u32, *const TransitionBarrier) = list.f(26);
            let transition = |before, after| {
                barrier(
                    l,
                    1,
                    &TransitionBarrier {
                        ty: 0,
                        flags: 0,
                        res: target,
                        sub: ALL_SUBRESOURCES,
                        before,
                        after,
                    },
                )
            };
            transition(STATE_PRESENT, STATE_RENDER_TARGET);
            drew = gpu.record_scene(
                list,
                (w, h),
                rtv,
                Some(self.depth.2),
                pose,
                verts,
                inst,
                None,
            );
            query(l, self.queries.raw(), 2, 1);
            transition(STATE_RENDER_TARGET, STATE_COPY_SOURCE);
            let src = CopyLoc {
                res: target,
                ty: 0,
                placed: PlacedFootprint {
                    offset: 0,
                    fp: Footprint {
                        format: 0,
                        width: 0,
                        height: 0,
                        depth: 0,
                        row_pitch: 0,
                    },
                },
            };
            let dst = CopyLoc {
                res: self.readback.raw(),
                ty: 1,
                placed: PlacedFootprint {
                    offset: 0,
                    fp: Footprint {
                        format: FORMAT_RGBA8_UNORM,
                        width: w,
                        height: h,
                        depth: 1,
                        row_pitch: self.row_pitch,
                    },
                },
            };
            let copy: unsafe extern "system" fn(
                P,
                *const CopyLoc,
                u32,
                u32,
                u32,
                *const CopyLoc,
                *const c_void,
            ) = list.f(16);
            copy(l, &dst, 0, 0, 0, &src, std::ptr::null());
            transition(STATE_COPY_SOURCE, STATE_PRESENT);
            let resolve: unsafe extern "system" fn(P, P, u32, u32, u32, P, u64) = list.f(54);
            resolve(l, self.queries.raw(), 2, 0, 2, self.timestamps.raw(), 0);
        }
        self.frame.submit(&gpu.queue)?;
        Ok(drew)
    }

    fn read(&self, (w, h): (u32, u32), freq: u64) -> Result<(Vec<u8>, f64)> {
        let row_bytes = w as usize * 4;
        let stride = self.row_pitch as usize;
        let mut image = vec![0; row_bytes * h as usize];
        unsafe {
            let read = |resource: &Com, end, f: &mut dyn FnMut(P)| -> Result<()> {
                let map: unsafe extern "system" fn(P, u32, *const Range, *mut P) -> HRESULT =
                    resource.f(8);
                let unmap: unsafe extern "system" fn(P, u32, *const Range) = resource.f(9);
                let mut p = out();
                hr(
                    "Map(window readback)",
                    map(resource.raw(), 0, &Range { begin: 0, end }, &mut p),
                )?;
                f(p);
                unmap(resource.raw(), 0, &Range { begin: 0, end: 0 });
                Ok(())
            };
            read(&self.readback, stride * h as usize, &mut |p| {
                for (y, row) in image.chunks_exact_mut(row_bytes).enumerate() {
                    std::ptr::copy_nonoverlapping(
                        p.cast::<u8>().add(y * stride),
                        row.as_mut_ptr(),
                        row_bytes,
                    );
                }
            })?;
            let mut ticks = 0;
            read(&self.timestamps, 16, &mut |p| {
                let ptr = p.cast::<u64>();
                ticks = (*ptr.add(1)).saturating_sub(*ptr);
            })?;
            Ok((image, ticks as f64 * 1e3 / freq as f64))
        }
    }
}

impl Gpu {
    /// Present twelve depth-cube poses; request a client resize before pose six.
    /// Proof-only: one frame in flight with synchronous readback on every frame.
    pub fn present_depth_proof(&mut self) -> Result<WindowRun> {
        self.present_proof(false)
    }

    /// Route a scripted D key press, repeat and release to the proof's own HWND.
    /// This tests Win32 message handling and a rendered response, not hardware input.
    pub fn present_keyboard_proof(&mut self) -> Result<WindowRun> {
        self.present_proof(true)
    }

    fn present_proof(&mut self, keyboard_proof: bool) -> Result<WindowRun> {
        let win = Window::open(320, 240)?;
        let mut keyboard = Keyboard::default();
        win.pump(0, None)?;
        let mut size = win.size()?;
        let swap = unsafe {
            let factory_raw = self.factory.raw();
            let factory =
                IDXGIFactory1::from_raw_borrowed(&factory_raw).expect("owned factory pointer");
            let factory: IDXGIFactory2 = checked("QueryInterface(IDXGIFactory2)", factory.cast())?;
            let queue_raw = self.queue.raw();
            let queue = IUnknown::from_raw_borrowed(&queue_raw).expect("owned queue pointer");
            checked(
                "MakeWindowAssociation",
                factory.MakeWindowAssociation(win.0, DXGI_MWA_NO_ALT_ENTER),
            )?;
            let swap = checked(
                "CreateSwapChainForHwnd",
                factory.CreateSwapChainForHwnd(
                    queue,
                    win.0,
                    &DXGI_SWAP_CHAIN_DESC1 {
                        Width: size.0,
                        Height: size.1,
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        BufferCount: BUFFERS,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        ..Default::default()
                    },
                    None,
                    None::<&IDXGIOutput>,
                ),
            )?;
            checked(
                "QueryInterface(IDXGISwapChain3)",
                swap.cast::<IDXGISwapChain3>(),
            )?
        };
        let mut targets = Targets::new(self, &swap, size)?;
        let mut frames = Vec::with_capacity(12);
        let mut resize_count = 0;
        let started = Instant::now();
        for index in 0..12 {
            let frame_start = Instant::now();
            if index == 6 {
                win.set_client_size(384, 272)?;
            }
            if keyboard_proof {
                match index {
                    3 => {
                        win.post_step(true, false)?;
                        win.post_step(true, true)?;
                    }
                    4 => win.post_step(false, true)?,
                    5 => {
                        win.post_step(true, false)?;
                        win.post_step(false, true)?;
                    }
                    _ => {}
                }
            }
            win.pump(index, keyboard_proof.then_some(&mut keyboard))?;
            let pose_index = index.wrapping_add(keyboard.offset);
            let client = win.size()?;
            if client != size {
                // The previous frame was fenced below before reading it. Release all
                // references and recorded lists before ResizeBuffers, then recreate views.
                drop(targets);
                unsafe {
                    checked(
                        "ResizeBuffers",
                        swap.ResizeBuffers(
                            BUFFERS,
                            client.0,
                            client.1,
                            DXGI_FORMAT_R8G8B8A8_UNORM,
                            DXGI_SWAP_CHAIN_FLAG(0),
                        ),
                    )?;
                }
                targets = Targets::new(self, &swap, client)?;
                size = client;
                resize_count += 1;
            }
            let buffer_index = unsafe { swap.GetCurrentBackBufferIndex() };
            let drew = targets.submit(self, size, pose_index, buffer_index)?;
            // Present goes through the single command queue, like every other submission.
            let presented = self.queue.present(swap.as_raw(), SYNC_INTERVAL, 0);
            let present_at_ms = started.elapsed().as_secs_f64() * 1e3;
            let drained = self.signal_and_wait();
            if presented != 0 {
                return Err(self.device_error(&format!(
                    "Present (frame {index}) did not return S_OK: HRESULT 0x{:08X}",
                    presented as u32
                )));
            }
            drained?;
            let (image, gpu_ms) = targets.read(size, self.timestamp_frequency())?;
            frames.push(WindowFrame {
                index,
                pose_index,
                width: size.0,
                height: size.1,
                buffer_index,
                draws: u32::from(drew),
                triangles: if drew { 12 } else { 0 },
                present_hresult: presented,
                present_at_ms,
                cpu_ms: frame_start.elapsed().as_secs_f64() * 1e3,
                gpu_ms,
                image,
            });
        }
        Ok(WindowRun {
            frames,
            resize_count,
            buffer_count: BUFFERS,
            sync_interval: SYNC_INTERVAL,
            tearing_allowed: false,
            format: "R8G8B8A8_UNORM",
            key_events: keyboard.events,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_ignores_unfocused_and_repeated_steps() {
        let mut state = Keyboard::default();
        state.key(0, 1, true, false, false);
        state.key(1, 2, true, false, true);
        state.key(1, 3, true, true, true);
        state.key(2, 4, false, true, true);
        state.key(3, 5, true, false, true);
        assert_eq!(state.offset, 2 * POSE_STEP);
        assert_eq!(
            state
                .events
                .iter()
                .map(|event| event.applied)
                .collect::<Vec<_>>(),
            [false, true, false, false, true]
        );
    }
}
