//! Windows Core Audio master volume helper.

use windows::Win32::Foundation::BOOL;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

pub fn init() {
    unsafe {
        // Ignore RPC_E_CHANGED_MODE if COM was already initialized differently.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn endpoint() -> Option<IAudioEndpointVolume> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}

pub fn get() -> Option<(f32, bool)> {
    unsafe {
        let vol = endpoint()?;
        let level = vol.GetMasterVolumeLevelScalar().ok()?.clamp(0.0, 1.0);
        let muted = vol.GetMute().ok()?.as_bool();
        Some((level, muted))
    }
}

pub fn adjust(delta: f32) -> Option<(f32, bool)> {
    unsafe {
        let vol = endpoint()?;
        let cur = vol.GetMasterVolumeLevelScalar().ok()?;
        let next = (cur + delta).clamp(0.0, 1.0);
        let mut muted = vol.GetMute().ok().map(|b| b.as_bool()).unwrap_or(false);
        if delta > 0.0 && muted {
            let _ = vol.SetMute(BOOL(0), std::ptr::null());
            muted = false;
        }
        vol.SetMasterVolumeLevelScalar(next, std::ptr::null()).ok()?;
        Some((next, muted))
    }
}

pub fn set(level: f32) -> Option<(f32, bool)> {
    unsafe {
        let vol = endpoint()?;
        let next = level.clamp(0.0, 1.0);
        let mut muted = vol.GetMute().ok().map(|b| b.as_bool()).unwrap_or(false);
        if next > 0.0 && muted {
            let _ = vol.SetMute(BOOL(0), std::ptr::null());
            muted = false;
        }
        vol.SetMasterVolumeLevelScalar(next, std::ptr::null()).ok()?;
        Some((next, muted))
    }
}

pub fn toggle_mute() -> Option<(f32, bool)> {
    unsafe {
        let vol = endpoint()?;
        let level = vol.GetMasterVolumeLevelScalar().ok()?.clamp(0.0, 1.0);
        let muted = vol.GetMute().ok()?.as_bool();
        let next_muted = !muted;
        vol.SetMute(BOOL(next_muted as i32), std::ptr::null()).ok()?;
        Some((level, next_muted))
    }
}
