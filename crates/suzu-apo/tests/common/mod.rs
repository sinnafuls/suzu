//! What Windows' audio engine does with an effect, and its format objects.
#![allow(dead_code)] // each test file uses a different part

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::WAVEFORMATEX;
use windows::Win32::System::Com::IClassFactory;
use windows::core::*;

pub const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

pub struct Effect {
    pub object: IAudioProcessingObject,
    pub realtime: IAudioProcessingObjectRT,
    pub configuration: IAudioProcessingObjectConfiguration,
}

impl Effect {
    pub fn new(factory: &IClassFactory) -> Self {
        let object: IAudioProcessingObject = unsafe { factory.CreateInstance(None) }.unwrap();
        Self {
            realtime: object.cast().unwrap(),
            configuration: object.cast().unwrap(),
            object,
        }
    }

    pub fn lock(
        &self,
        input: &IAudioMediaType,
        output: &IAudioMediaType,
        frames: [u32; 2],
    ) -> HRESULT {
        let descriptor = |media: &IAudioMediaType, frames| APO_CONNECTION_DESCRIPTOR {
            u32MaxFrameCount: frames,
            // The audio engine keeps its own reference.
            pFormat: ManuallyDrop::new(Some(media.clone())),
            u32Signature: u32::from_be_bytes(*b"ACDS"),
            ..Default::default()
        };
        let mut from = descriptor(input, frames[0]);
        let mut to = descriptor(output, frames[1]);
        let result = unsafe {
            let vtable = Interface::vtable(&self.configuration);
            (vtable.LockForProcess)(
                self.configuration.as_raw(),
                1,
                &(&raw const from),
                1,
                &(&raw const to),
            )
        };
        unsafe {
            ManuallyDrop::drop(&mut from.pFormat);
            ManuallyDrop::drop(&mut to.pFormat);
        }
        result
    }

    /// Returns the output's frame count and flags.
    pub fn process(
        &self,
        from: *const f32,
        to: *mut f32,
        frames: u32,
        flags: APO_BUFFER_FLAGS,
    ) -> (u32, APO_BUFFER_FLAGS) {
        let input = APO_CONNECTION_PROPERTY {
            pBuffer: from as usize,
            u32ValidFrameCount: frames,
            u32BufferFlags: flags,
            u32Signature: u32::from_be_bytes(*b"ACPS"),
        };
        let mut output = APO_CONNECTION_PROPERTY {
            pBuffer: to as usize,
            u32ValidFrameCount: 12_345,
            ..input
        };
        let mut to = &raw mut output;
        unsafe {
            let vtable = Interface::vtable(&self.realtime);
            (vtable.APOProcess)(self.realtime.as_raw(), 1, &(&raw const input), 1, &mut to);
        }
        (output.u32ValidFrameCount, output.u32BufferFlags)
    }
}

/// A stand-in for the audio engine's format object.
#[repr(C)]
struct Media {
    vtable: &'static IAudioMediaType_Vtbl,
    references: AtomicU32,
    format: UNCOMPRESSEDAUDIOFORMAT,
    compressed: bool,
}

pub static LIVE_MEDIA: AtomicU32 = AtomicU32::new(0);

static MEDIA: IAudioMediaType_Vtbl = {
    unsafe extern "system" fn query(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        unsafe {
            if *iid != IUnknown::IID && *iid != IAudioMediaType::IID {
                *out = std::ptr::null_mut();
                return E_NOINTERFACE;
            }
            add(this);
            *out = this;
            S_OK
        }
    }
    unsafe extern "system" fn add(this: *mut c_void) -> u32 {
        unsafe {
            (*this.cast::<Media>())
                .references
                .fetch_add(1, Ordering::SeqCst)
                + 1
        }
    }
    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        unsafe {
            let left = (*this.cast::<Media>())
                .references
                .fetch_sub(1, Ordering::SeqCst)
                - 1;
            if left == 0 {
                drop(Box::from_raw(this.cast::<Media>()));
                LIVE_MEDIA.fetch_sub(1, Ordering::SeqCst);
            }
            left
        }
    }
    unsafe extern "system" fn compressed(this: *mut c_void, out: *mut BOOL) -> HRESULT {
        unsafe { *out = (*this.cast::<Media>()).compressed.into() };
        S_OK
    }
    unsafe extern "system" fn equal(_: *mut c_void, _: *mut c_void, _: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn wave(_: *mut c_void) -> *mut WAVEFORMATEX {
        std::ptr::null_mut()
    }
    unsafe extern "system" fn uncompressed(
        this: *mut c_void,
        out: *mut UNCOMPRESSEDAUDIOFORMAT,
    ) -> HRESULT {
        unsafe { *out = (*this.cast::<Media>()).format };
        S_OK
    }
    IAudioMediaType_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: query,
            AddRef: add,
            Release: release,
        },
        IsCompressedFormat: compressed,
        IsEqual: equal,
        GetAudioFormat: wave,
        GetUncompressedAudioFormat: uncompressed,
    }
};

pub fn make_media(format: UNCOMPRESSEDAUDIOFORMAT, compressed: bool) -> IAudioMediaType {
    LIVE_MEDIA.fetch_add(1, Ordering::SeqCst);
    let media = Box::new(Media {
        vtable: &MEDIA,
        references: AtomicU32::new(1),
        format,
        compressed,
    });
    let _ = media.vtable;
    unsafe { IAudioMediaType::from_raw(Box::into_raw(media).cast()) }
}

pub fn media(kind: GUID, channels: u32, bits: u32, rate: f32) -> IAudioMediaType {
    let format = UNCOMPRESSEDAUDIOFORMAT {
        guidFormatType: kind,
        dwSamplesPerFrame: channels,
        dwBytesPerSampleContainer: bits / 8,
        dwValidBitsPerSample: bits,
        fFramesPerSecond: rate,
        dwChannelMask: 3,
    };
    make_media(format, false)
}

pub fn random(seed: &mut u64) -> u32 {
    *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    (*seed >> 32) as u32
}

/// Every bit pattern there is, also NaN, infinity and denormals.
pub fn noise(len: usize, seed: &mut u64) -> Vec<f32> {
    (0..len).map(|_| f32::from_bits(random(seed))).collect()
}
