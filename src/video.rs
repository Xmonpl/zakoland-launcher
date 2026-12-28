//! Live video decoded by the system (AVPlayer, Windows MediaPlayer) and drawn as a GPUI element.
//! Child views are no option: on Windows GPUI composes its picture above them.

/// Linux has no system decoder we can count on, so channels open in the browser there.
pub(crate) const NATIVE: bool = cfg!(any(target_os = "macos", target_os = "windows"));

#[cfg(target_os = "macos")]
pub(crate) use mac::{Playback, Video};
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) use none::{Playback, Video};
#[cfg(target_os = "windows")]
pub(crate) use win::{Playback, Video};

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)] // from the macros of objc 0.2
mod mac {
    use core_foundation::base::TCFType;
    use core_video::pixel_buffer::{CVPixelBuffer, CVPixelBufferRef, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange};
    use gpui::{AnyElement, App, ObjectFit, prelude::*, surface};
    use objc::{
        class, msg_send,
        rc::{StrongPtr, autoreleasepool},
        runtime::{BOOL, Object, YES},
        sel, sel_impl,
    };
    use std::ffi::CString;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CMTime {
        value: i64,
        timescale: i32,
        flags: u32,
        epoch: i64,
    }

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" {
        fn CACurrentMediaTime() -> f64;
    }

    pub(crate) struct Playback {
        player: StrongPtr,
        item: StrongPtr,
    }

    pub(crate) struct Video {
        playback: Playback,
        output: StrongPtr,
        frame: Option<CVPixelBuffer>,
    }

    unsafe fn string(text: &str) -> anyhow::Result<*mut Object> {
        let text = CString::new(text)?;
        Ok(unsafe { msg_send![class!(NSString), stringWithUTF8String: text.as_ptr()] })
    }

    impl Playback {
        fn open(url: &str, volume: f32, output: Option<&StrongPtr>) -> anyhow::Result<Self> {
            autoreleasepool(|| unsafe {
                let url: *mut Object = msg_send![class!(NSURL), URLWithString: string(url)?];
                anyhow::ensure!(!url.is_null(), "Zły adres transmisji");
                let item: *mut Object = msg_send![class!(AVPlayerItem), playerItemWithURL: url];
                let item = StrongPtr::retain(item);
                if let Some(output) = output {
                    let _: () = msg_send![*item, addOutput: **output];
                }
                let player: *mut Object = msg_send![class!(AVPlayer), playerWithPlayerItem: *item];
                let player = StrongPtr::retain(player);
                if output.is_none() {
                    let _: () = msg_send![*player, setMuted: YES];
                }
                let _: () = msg_send![*player, setVolume: volume];
                let _: () = msg_send![*player, play];
                Ok(Self { player, item })
            })
        }

        pub fn background(url: &str) -> anyhow::Result<Self> {
            Self::open(url, 0., None)
        }

        pub fn failed(&self) -> bool {
            const FAILED: isize = 2; // AVPlayerItemStatusFailed
            let status: isize = unsafe { msg_send![*self.item, status] };
            status == FAILED
        }
    }

    impl Drop for Playback {
        fn drop(&mut self) {
            let nothing: *mut Object = std::ptr::null_mut();
            unsafe {
                let _: () = msg_send![*self.player, pause];
                let _: () = msg_send![*self.player, replaceCurrentItemWithPlayerItem: nothing];
            }
        }
    }

    impl Video {
        pub fn open(url: &str, volume: f32) -> anyhow::Result<Self> {
            autoreleasepool(|| unsafe {
                // The only format GPUI's surface accepts (kCVPixelBufferPixelFormatTypeKey, ...MetalCompatibilityKey).
                let format: *mut Object =
                    msg_send![class!(NSNumber), numberWithUnsignedInt: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange];
                let metal: *mut Object = msg_send![class!(NSNumber), numberWithBool: YES];
                let attributes: *mut Object = msg_send![class!(NSMutableDictionary), dictionary];
                let _: () = msg_send![attributes, setObject: format forKey: string("PixelFormatType")?];
                let _: () = msg_send![attributes, setObject: metal forKey: string("MetalCompatibility")?];
                let output: *mut Object = msg_send![class!(AVPlayerItemVideoOutput), alloc];
                let output = StrongPtr::new(msg_send![output, initWithPixelBufferAttributes: attributes]);
                let playback = Playback::open(url, volume, Some(&output))?;
                Ok(Video { playback, output, frame: None })
            })
        }

        pub fn set_volume(&self, volume: f32) {
            let _: () = unsafe { msg_send![*self.playback.player, setVolume: volume] };
        }

        pub fn failed(&self) -> bool {
            self.playback.failed()
        }

        /// Takes the picture due now; false when it is still the previous one.
        pub fn next_frame(&mut self, _: &mut App) -> bool {
            autoreleasepool(|| unsafe {
                let time: CMTime = msg_send![*self.output, itemTimeForHostTime: CACurrentMediaTime()];
                let new: BOOL = msg_send![*self.output, hasNewPixelBufferForItemTime: time];
                if new != YES {
                    return false;
                }
                let buffer: CVPixelBufferRef = msg_send![*self.output, copyPixelBufferForItemTime: time
                    itemTimeForDisplay: std::ptr::null_mut::<CMTime>()];
                if buffer.is_null() {
                    return false;
                }
                self.frame = Some(CVPixelBuffer::wrap_under_create_rule(buffer));
                true
            })
        }

        pub fn view(&self) -> Option<AnyElement> {
            let frame = self.frame.clone()?;
            Some(surface(frame).size_full().object_fit(ObjectFit::Contain).into_any_element())
        }

        pub fn close(self, _: &mut App) {}
    }
}

#[cfg(target_os = "windows")]
mod win {
    use gpui::{AnyElement, App, ObjectFit, RenderImage, img, prelude::*};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use windows::{
        Foundation::{TypedEventHandler, Uri},
        Graphics::DirectX::Direct3D11::IDirect3DSurface,
        Media::{Core::MediaSource, Playback::MediaPlayer},
        Win32::{
            Foundation::HMODULE,
            Graphics::{
                Direct3D::D3D_DRIVER_TYPE_HARDWARE,
                Direct3D11::*,
                Dxgi::{
                    Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                    IDXGISurface,
                },
            },
            System::WinRT::Direct3D11::CreateDirect3D11SurfaceFromDXGISurface,
        },
        core::{HSTRING, Interface},
    };

    /// Copies the decoder's picture to memory; GPUI on Windows can only draw images from memory.
    struct Screen {
        context: ID3D11DeviceContext,
        target: ID3D11Texture2D,
        readable: ID3D11Texture2D,
        width: u32,
        height: u32,
    }

    impl Screen {
        fn new(width: u32, height: u32) -> windows::core::Result<Self> {
            let (mut device, mut context) = (None, None);
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
            }
            let device: ID3D11Device = device.ok_or_else(windows::core::Error::empty)?;
            let texture = |usage, bind: u32, access: u32| {
                let description = D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: usage,
                    BindFlags: bind,
                    CPUAccessFlags: access,
                    MiscFlags: 0,
                };
                let mut texture = None;
                unsafe { device.CreateTexture2D(&description, None, Some(&mut texture))? };
                texture.ok_or_else(windows::core::Error::empty)
            };
            Ok(Screen {
                target: texture(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?,
                readable: texture(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32)?,
                context: context.ok_or_else(windows::core::Error::empty)?,
                width,
                height,
            })
        }

        /// The current picture as BGRA, which is what GPUI expects in `RenderImage`.
        fn read(&self, player: &MediaPlayer) -> windows::core::Result<Vec<u8>> {
            let row = self.width as usize * 4;
            let mut pixels = Vec::with_capacity(row * self.height as usize);
            unsafe {
                let surface = CreateDirect3D11SurfaceFromDXGISurface(&self.target.cast::<IDXGISurface>()?)?;
                player.CopyFrameToVideoSurface(&surface.cast::<IDirect3DSurface>()?)?;
                self.context.CopyResource(&self.readable, &self.target);
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                self.context.Map(&self.readable, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                for y in 0..self.height as usize {
                    let line = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                    pixels.extend_from_slice(std::slice::from_raw_parts(line, row));
                }
                self.context.Unmap(&self.readable, 0);
            }
            Ok(pixels)
        }
    }

    pub(crate) struct Playback {
        player: MediaPlayer,
        failed: Arc<AtomicBool>,
    }

    impl Playback {
        fn new() -> anyhow::Result<Self> {
            let player = MediaPlayer::new()?;
            let failed = Arc::new(AtomicBool::new(false));
            let failure = failed.clone();
            player.MediaFailed(&TypedEventHandler::new(move |_, _| {
                failure.store(true, Ordering::SeqCst);
                Ok(())
            }))?;
            Ok(Self { player, failed })
        }

        fn play(&self, url: &str) -> anyhow::Result<()> {
            self.player.SetSource(&MediaSource::CreateFromUri(&Uri::CreateUri(&HSTRING::from(url))?)?)?;
            self.player.Play()?;
            Ok(())
        }

        pub fn background(url: &str) -> anyhow::Result<Self> {
            let playback = Self::new()?;
            playback.player.SetIsMuted(true)?;
            playback.player.SetVolume(0.)?;
            playback.play(url)?;
            Ok(playback)
        }

        pub fn failed(&self) -> bool {
            self.failed.load(Ordering::SeqCst)
        }
    }

    impl Drop for Playback {
        fn drop(&mut self) {
            let _ = self.player.Close();
        }
    }

    pub(crate) struct Video {
        playback: Playback,
        latest: Arc<Mutex<Option<Vec<u8>>>>,
        size: (u32, u32),
        frame: Option<Arc<RenderImage>>,
        /// Still in the picture on the screen until the next draw, so it is freed one frame later.
        previous: Option<Arc<RenderImage>>,
    }

    impl Video {
        pub fn open(url: &str, volume: f32) -> anyhow::Result<Self> {
            // shortcut: every stream is scaled to 16:9 and at most 720p; read NaturalVideoWidth if someone streams in 4:3
            let size = (1280, 720);
            let screen = Screen::new(size.0, size.1)?;
            let latest = Arc::new(Mutex::new(None));
            let playback = Playback::new()?;
            let player = &playback.player;
            player.SetIsVideoFrameServerEnabled(true)?;
            player.SetVolume(volume.into())?;
            let frames = latest.clone();
            player.VideoFrameAvailable(&TypedEventHandler::new(move |player: windows::core::Ref<MediaPlayer>, _| {
                let pixels = screen.read(player.ok()?)?;
                *frames.lock().unwrap_or_else(|e| e.into_inner()) = Some(pixels);
                Ok(())
            }))?;
            playback.play(url)?;
            Ok(Video { playback, latest, size, frame: None, previous: None })
        }

        pub fn set_volume(&self, volume: f32) {
            let _ = self.playback.player.SetVolume(volume.into());
        }

        pub fn failed(&self) -> bool {
            self.playback.failed()
        }

        pub fn next_frame(&mut self, cx: &mut App) -> bool {
            let pixels = self.latest.lock().unwrap_or_else(|e| e.into_inner()).take();
            let Some(buffer) = pixels.and_then(|p| image::RgbaImage::from_raw(self.size.0, self.size.1, p)) else {
                return false;
            };
            if let Some(old) = self.previous.take() {
                cx.drop_image(old, None);
            }
            self.previous = self.frame.replace(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])));
            true
        }

        pub fn view(&self) -> Option<AnyElement> {
            let frame = self.frame.clone()?;
            Some(img(frame).size_full().object_fit(ObjectFit::Contain).into_any_element())
        }

        pub fn close(self, cx: &mut App) {
            drop(self.playback);
            for image in [self.previous, self.frame].into_iter().flatten() {
                cx.drop_image(image, None);
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod none {
    use gpui::{AnyElement, App};

    pub(crate) enum Playback {}

    impl Playback {
        pub fn background(_: &str) -> anyhow::Result<Self> {
            anyhow::bail!("Brak systemowego odtwarzacza")
        }
        pub fn failed(&self) -> bool {
            true
        }
    }

    pub(crate) enum Video {}

    impl Video {
        pub fn open(_: &str, _: f32) -> anyhow::Result<Self> {
            anyhow::bail!("Brak systemowego odtwarzacza")
        }
        pub fn set_volume(&self, _: f32) {}
        pub fn failed(&self) -> bool {
            true
        }
        pub fn next_frame(&mut self, _: &mut App) -> bool {
            false
        }
        pub fn view(&self) -> Option<AnyElement> {
            None
        }
        pub fn close(self, _: &mut App) {}
    }
}
