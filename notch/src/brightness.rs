//! Sets the built-in display's brightness through WMI (WmiMonitorBrightnessMethods), the same path
//! Windows' own slider uses. No admin rights needed. External monitors (DDC/CI) aren't covered.
//!
//! WMI calls take tens of milliseconds, so they run on their own MTA thread; while one is in flight
//! newer requests replace older ones, so a fast drag never queues up a backlog.

use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
    WBEM_INFINITE, WbemLocator,
};
use windows_core::{BSTR, Result, w};

// From Rpc; not worth a feature for two constants.
const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;

pub struct Brightness {
    tx: Sender<u8>,
}

impl Brightness {
    pub fn start() -> Self {
        let (tx, rx) = channel();
        if let Err(e) = std::thread::Builder::new().name("brightness".into()).spawn(move || worker(rx)) {
            crate::log::error(&format!("brightness thread: {e}"));
        }
        Self { tx }
    }

    /// Asks for a new brightness, 0..=100. Returns at once.
    pub fn set(&self, percent: u8) {
        let _ = self.tx.send(percent.min(100));
    }
}

fn worker(rx: Receiver<u8>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut wmi: Option<Wmi> = None;
    while let Ok(mut v) = rx.recv() {
        // Only the newest value matters.
        while let Ok(newer) = rx.try_recv() {
            v = newer;
        }
        if wmi.is_none() {
            wmi = crate::log::check("brightness wmi", Wmi::connect());
        }
        if let Some(w) = &wmi
            && let Err(e) = w.set(v)
        {
            crate::log::error(&format!("set brightness: {e:?}"));
            // Reconnect next time (the display may have changed).
            wmi = None;
        }
    }
}

struct Wmi {
    svc: IWbemServices,
    /// Object path of the panel's WmiMonitorBrightnessMethods instance.
    path: BSTR,
    params: IWbemClassObject,
}

impl Wmi {
    fn connect() -> Result<Self> {
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let empty = BSTR::new();
            let svc = locator.ConnectServer(&BSTR::from("root\\WMI"), &empty, &empty, &empty, 0, &empty, None)?;
            CoSetProxyBlanket(&svc, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;

            let flags = WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0);
            let found = svc.ExecQuery(&BSTR::from("WQL"), &BSTR::from("SELECT * FROM WmiMonitorBrightnessMethods"), flags, None)?;
            let mut row = [None];
            let mut n = 0;
            found.Next(WBEM_INFINITE, &mut row, &mut n).ok()?;
            let instance = row[0].take().ok_or_else(|| windows_core::Error::new(windows::Win32::Foundation::E_FAIL, "no built-in display"))?;
            let mut path = VARIANT::default();
            instance.Get(w!("__PATH"), 0, &mut path, None, None)?;
            let path = BSTR::try_from(&path)?;

            let mut class = None;
            svc.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut class), None)?;
            let class = class.ok_or_else(windows_core::Error::empty)?;
            let mut signature = None;
            class.GetMethod(w!("WmiSetBrightness"), 0, &mut signature, std::ptr::null_mut())?;
            let params = signature.ok_or_else(windows_core::Error::empty)?.SpawnInstance(0)?;
            // Apply at once rather than over a timeout.
            params.Put(w!("Timeout"), 0, &VARIANT::from(0i32), 0)?;
            Ok(Self { svc, path, params })
        }
    }

    fn set(&self, percent: u8) -> Result<()> {
        unsafe {
            self.params.Put(w!("Brightness"), 0, &VARIANT::from(percent), 0)?;
            self.svc.ExecMethod(&self.path, &BSTR::from("WmiSetBrightness"), WBEM_GENERIC_FLAG_TYPE(0), None, &self.params, None, None)
        }
    }
}
