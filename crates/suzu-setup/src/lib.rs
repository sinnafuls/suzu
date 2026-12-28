//! Read-only questions about Windows audio. Nothing here changes the system.

use std::path::PathBuf;

use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_Device_FriendlyName, PKEY_DeviceInterface_FriendlyName,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_UNPLUGGED, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, PKEY_AudioEngine_DeviceFormat, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Variant::VT_BLOB;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{Result, w};

#[derive(Clone, Debug, PartialEq)]
pub struct OutputDevice {
    /// Windows' endpoint ID: `{0.0.0.00000000}.{guid}`.
    pub id: String,
    /// The short name, like "MOONDROP Dawn Pro".
    pub name: String,
    /// The full name, like "Speakers (MOONDROP Dawn Pro)".
    pub full_name: String,
    /// `None` when Windows has not recorded a format.
    pub sample_rate: Option<f64>,
    pub connected: bool,
    pub is_default: bool,
}

/// Every output that is connected, or known and unplugged.
pub fn output_devices() -> Result<Vec<OutputDevice>> {
    let _com = Com::start();
    // SAFETY: COM is running on this thread until `_com` drops, which is after
    // every interface below.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let default = all
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .and_then(|device| device_id(&device))
            .ok();
        let wanted = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0);
        let list = all.EnumAudioEndpoints(eRender, wanted)?;
        let mut devices = Vec::new();
        for index in 0..list.GetCount()? {
            // One broken device should not hide the others.
            if let Ok(device) = list
                .Item(index)
                .and_then(|d| describe(&d, default.as_deref()))
            {
                devices.push(device);
            }
        }
        Ok(devices)
    }
}

/// # Safety
/// COM must be running on this thread.
unsafe fn describe(device: &IMMDevice, default: Option<&str>) -> Result<OutputDevice> {
    // SAFETY: the caller keeps COM running, and `device` is a live interface.
    unsafe {
        let id = device_id(device)?;
        let store = device.OpenPropertyStore(STGM_READ)?;
        let full_name = text(&store, &PKEY_Device_FriendlyName).unwrap_or_else(|| id.clone());
        Ok(OutputDevice {
            name: text(&store, &PKEY_DeviceInterface_FriendlyName)
                .unwrap_or_else(|| full_name.clone()),
            full_name,
            sample_rate: sample_rate(&store),
            connected: device.GetState()? == DEVICE_STATE_ACTIVE,
            is_default: default == Some(id.as_str()),
            id,
        })
    }
}

/// # Safety
/// COM must be running on this thread.
unsafe fn device_id(device: &IMMDevice) -> Result<String> {
    // SAFETY: `GetId` returns a NUL-terminated string that we own. It is copied
    // before it is freed, and not used after.
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string();
        CoTaskMemFree(Some(raw.as_ptr().cast()));
        Ok(id?)
    }
}

/// # Safety
/// COM must be running on this thread.
unsafe fn text(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: the caller keeps COM running, and `store` is a live interface.
    let value = unsafe { store.GetValue(key) }.ok()?.to_string();
    (!value.is_empty()).then_some(value)
}

/// # Safety
/// COM must be running on this thread.
unsafe fn sample_rate(store: &IPropertyStore) -> Option<f64> {
    // SAFETY: the union is read as a blob only after checking that it is one.
    // The size is checked before the unaligned read, and `value` keeps the
    // memory alive until the end of the block.
    unsafe {
        let value: PROPVARIANT = store.GetValue(&PKEY_AudioEngine_DeviceFormat).ok()?;
        let inner = &value.Anonymous.Anonymous;
        if inner.vt != VT_BLOB {
            return None;
        }
        let blob = inner.Anonymous.blob;
        if blob.pBlobData.is_null() || (blob.cbSize as usize) < size_of::<WAVEFORMATEX>() {
            return None;
        }
        let format = blob.pBlobData.cast::<WAVEFORMATEX>().read_unaligned();
        Some(f64::from(format.nSamplesPerSec))
    }
}

/// Where Equalizer APO keeps `config.txt`, if it is installed.
pub fn equalizer_apo_config_dir() -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: `bytes` is the true size of `buffer`, and both outlive the call.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\EqualizerAPO"),
            w!("ConfigPath"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let path = String::from_utf16(&buffer[..end]).ok()?;
    (!path.is_empty()).then(|| path.into())
}

struct Com(bool);

impl Com {
    fn start() -> Self {
        // SAFETY: paired with `CoUninitialize` in `drop` when it succeeds. The
        // window thread already has COM in this same mode, which only adds a
        // reference. If another mode is active, COM is usable as it is.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful call in `start`, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    /// CI machines have no audio devices, so this only checks what comes back.
    #[test]
    fn listed_devices_make_sense() {
        let devices = super::output_devices().unwrap_or_default();
        for device in &devices {
            println!("{device:?}");
            assert!(!device.id.is_empty() && !device.name.is_empty());
            assert!(
                device
                    .sample_rate
                    .is_none_or(|r| (8_000.0..=768_000.0).contains(&r))
            );
        }
        assert!(devices.iter().filter(|d| d.is_default).count() <= 1);
        println!("Equalizer APO: {:?}", super::equalizer_apo_config_dir());
    }
}
