//! Which audio formats the engine takes: 32-bit float, the same in and out.

use std::ffi::c_void;
use std::ops::RangeInclusive;

use windows::Win32::Media::Audio::Apo::{IAudioMediaType, UNCOMPRESSEDAUDIOFORMAT};
use windows::core::{GUID, Interface};

const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const CHANNELS: RangeInclusive<u32> = 1..=64;
const RATES: RangeInclusive<f32> = 8_000.0..=768_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub channels: u32,
    pub rate: f32,
    mask: u32,
}

impl Format {
    /// `None` for anything the engine does not take.
    ///
    /// # Safety
    /// `media` must be null or a live `IAudioMediaType`.
    pub unsafe fn read(media: *mut c_void) -> Option<Self> {
        let mut raw = UNCOMPRESSEDAUDIOFORMAT::default();
        // SAFETY: `media` is live when it is not null, and stays the caller's.
        // `raw` is valid for writes.
        unsafe {
            let media = IAudioMediaType::from_raw_borrowed(&media)?;
            // Not every version fails for a compressed format.
            if media.IsCompressedFormat().ok()?.as_bool() {
                return None;
            }
            media.GetUncompressedAudioFormat(&mut raw).ok()?;
        }
        let float = raw.guidFormatType == FLOAT
            && raw.dwBytesPerSampleContainer == 4
            && raw.dwValidBitsPerSample == 32;
        // A rate of NaN is in no range.
        let sane =
            CHANNELS.contains(&raw.dwSamplesPerFrame) && RATES.contains(&raw.fFramesPerSecond);
        (float && sane).then_some(Self {
            channels: raw.dwSamplesPerFrame,
            rate: raw.fFramesPerSecond,
            mask: raw.dwChannelMask,
        })
    }
}
