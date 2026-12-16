//! Master volume through Core Audio. Change and device-switch events arrive on audio threads
//! and are posted to the UI window; nothing here polls.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl, IAudioMeterInformation,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToBSTR;
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance, STGM_READ};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::{PCWSTR, Result, implement};

/// Posted with wParam = volume in 0..=1000, lParam = muted (0/1).
pub const VOLUME_SCALE: f32 = 1000.0;

pub struct Audio {
    enumerator: IMMDeviceEnumerator,
    device_events: IMMNotificationClient,
    endpoint: Option<(IAudioEndpointVolume, IAudioEndpointVolumeCallback)>,
    device: Option<IMMDevice>,
    meter: Option<IAudioMeterInformation>,
    hwnd: isize,
    volume_msg: u32,
}

impl Audio {
    /// `volume_msg` fires on every volume or mute change, `device_msg` when the default output device changes.
    pub fn new(hwnd: HWND, volume_msg: u32, device_msg: u32) -> Result<Self> {
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
            let device_events: IMMNotificationClient = DeviceEvents { hwnd: hwnd.0 as isize, msg: device_msg }.into();
            enumerator.RegisterEndpointNotificationCallback(&device_events)?;
            let mut audio = Self { enumerator, device_events, endpoint: None, device: None, meter: None, hwnd: hwnd.0 as isize, volume_msg };
            audio.bind_default();
            Ok(audio)
        }
    }

    /// (Re)binds to the current default output. Called at start and when the user switches device.
    pub fn bind_default(&mut self) {
        self.unbind();
        let bound = unsafe {
            (|| -> Result<_> {
                let device = self.enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
                let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
                let callback: IAudioEndpointVolumeCallback = VolumeEvents { hwnd: self.hwnd, msg: self.volume_msg }.into();
                volume.RegisterControlChangeNotify(&callback)?;
                Ok((device, volume, callback))
            })()
        };
        // No output device at all is a normal state (e.g. headphones unplugged on a desktop).
        match bound {
            Ok((device, volume, callback)) => {
                self.meter = unsafe { device.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) }.ok();
                self.device = Some(device);
                self.endpoint = Some((volume, callback));
            }
            Err(_) => {
                self.device = None;
                self.meter = None;
            }
        }
    }

    fn unbind(&mut self) {
        if let Some((volume, callback)) = self.endpoint.take() {
            unsafe {
                let _ = volume.UnregisterControlChangeNotify(&callback);
            }
        }
    }

    /// Friendly name of the current output, e.g. "Headphones (AirPods Pro)".
    pub fn device_name(&self) -> Option<String> {
        unsafe {
            let store = self.device.as_ref()?.OpenPropertyStore(STGM_READ).ok()?;
            let value = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
            let name = String::try_from(PropVariantToBSTR(&value).ok()?).ok()?;
            (!name.is_empty()).then_some(name)
        }
    }

    /// Left/right peak levels (linear 0..1) of what is playing right now. One cheap call, no capture stream.
    pub fn peaks(&self) -> Option<(f32, f32)> {
        let meter = self.meter.as_ref()?;
        unsafe {
            let mut ch = [0f32; 2];
            match meter.GetMeteringChannelCount().ok()? {
                0 => None,
                1 => {
                    meter.GetChannelsPeakValues(&mut ch[..1]).ok()?;
                    Some((ch[0], ch[0]))
                }
                _ => {
                    meter.GetChannelsPeakValues(&mut ch).ok()?;
                    Some((ch[0], ch[1]))
                }
            }
        }
    }

    pub fn get(&self) -> Option<(f32, bool)> {
        let (v, _) = self.endpoint.as_ref()?;
        unsafe { Some((v.GetMasterVolumeLevelScalar().ok()?, v.GetMute().ok()?.as_bool())) }
    }

    pub fn set(&self, level: f32) {
        if let Some((v, _)) = &self.endpoint {
            unsafe {
                let level = level.clamp(0.0, 1.0);
                let _ = v.SetMasterVolumeLevelScalar(level, std::ptr::null());
                // Dragging up from silence should unmute, the way the Windows slider does.
                if level > 0.0 {
                    let _ = v.SetMute(false, std::ptr::null());
                }
            }
        }
    }

    /// Steps by `step` (e.g. 0.02), snapping to the step grid so repeated presses land on round numbers.
    pub fn step(&self, step: f32) {
        if let Some((level, _)) = self.get() {
            let n = (level / step.abs()).round() + step.signum();
            self.set(n * step.abs());
        }
    }

    pub fn toggle_mute(&self) {
        if let (Some((v, _)), Some((_, muted))) = (&self.endpoint, self.get()) {
            unsafe {
                let _ = v.SetMute(!muted, std::ptr::null());
            }
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.unbind();
        unsafe {
            let _ = self.enumerator.UnregisterEndpointNotificationCallback(&self.device_events);
        }
    }
}

fn post(hwnd: isize, msg: u32, wp: usize, lp: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(wp), LPARAM(lp));
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeEvents {
    hwnd: isize,
    msg: u32,
}

impl IAudioEndpointVolumeCallback_Impl for VolumeEvents_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if let Some(d) = unsafe { data.as_ref() } {
            let level = (d.fMasterVolume.clamp(0.0, 1.0) * VOLUME_SCALE).round() as usize;
            post(self.hwnd, self.msg, level, d.bMuted.as_bool() as isize);
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceEvents {
    hwnd: isize,
    msg: u32,
}

impl IMMNotificationClient_Impl for DeviceEvents_Impl {
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eMultimedia {
            post(self.hwnd, self.msg, 0, 0);
        }
        Ok(())
    }
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}
