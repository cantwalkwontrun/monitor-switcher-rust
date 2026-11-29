//! Read-only enumeration of present monitor interfaces, without searching display routes.
use crate::model::{AppResult, key, strong_path};
use std::{
    collections::BTreeSet,
    mem::{offset_of, size_of},
    ptr,
};
use windows_sys::Win32::{
    Devices::{DeviceAndDriverInstallation::*, Display::GUID_DEVINTERFACE_MONITOR},
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, GetLastError},
};

struct DeviceSet(HDEVINFO);
impl Drop for DeviceSet {
    fn drop(&mut self) {
        unsafe {
            SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

fn interface_path(data: &[u16]) -> AppResult<String> {
    let end = data
        .iter()
        .position(|character| *character == 0)
        .ok_or("Windows returned an unterminated monitor interface path.")?;
    let path = key(&String::from_utf16(&data[..end])
        .map_err(|_| "Windows returned an invalid monitor interface path.")?);
    if !strong_path(&path) {
        return Err("Windows returned an unrecognised monitor interface identity.".into());
    }
    Ok(path)
}

pub fn present_paths() -> AppResult<BTreeSet<String>> {
    let devices = unsafe {
        SetupDiGetClassDevsW(
            &GUID_DEVINTERFACE_MONITOR,
            ptr::null(),
            ptr::null_mut(),
            DIGCF_DEVICEINTERFACE | DIGCF_PRESENT,
        )
    };
    if devices == -1 {
        return Err(format!(
            "Unable to enumerate present monitors ({}).",
            unsafe { GetLastError() }
        ));
    }
    let devices = DeviceSet(devices);
    let mut paths = BTreeSet::new();
    for index in 0..16384 {
        let mut interface = SP_DEVICE_INTERFACE_DATA::default();
        interface.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
        if unsafe {
            SetupDiEnumDeviceInterfaces(
                devices.0,
                ptr::null(),
                &GUID_DEVINTERFACE_MONITOR,
                index,
                &mut interface,
            )
        } == 0
        {
            let error = unsafe { GetLastError() };
            if error == ERROR_NO_MORE_ITEMS {
                return Ok(paths);
            }
            return Err(format!("Monitor interface enumeration failed ({error})."));
        }
        let mut required = 0;
        let sized = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                devices.0,
                &interface,
                ptr::null_mut(),
                0,
                &mut required,
                ptr::null_mut(),
            )
        };
        if sized != 0
            || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER
            || !(size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32..=65536).contains(&required)
        {
            return Err(
                "Unable to size a present monitor interface. Refresh after detection settles."
                    .into(),
            );
        }
        // u64 storage provides the alignment required by the native detail structure.
        let mut buffer = vec![0_u64; (required as usize).div_ceil(size_of::<u64>())];
        let detail = buffer
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        let mut written = required;
        if unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                devices.0,
                &interface,
                detail,
                required,
                &mut written,
                ptr::null_mut(),
            )
        } == 0
            || written > required
            || written < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32
        {
            return Err(
                "A monitor changed during interface detection. Refresh after detection settles."
                    .into(),
            );
        }
        let path_offset = offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
        let path = unsafe {
            std::slice::from_raw_parts(
                ptr::addr_of!((*detail).DevicePath).cast::<u16>(),
                (written as usize - path_offset) / size_of::<u16>(),
            )
        };
        paths.insert(interface_path(path)?);
    }
    Err("Windows returned an excessive number of monitor interfaces.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitor_interface_paths_require_valid_terminated_physical_identities() {
        let expected = r"\\?\DISPLAY#MODEL#A#{GUID}";
        let mut valid: Vec<_> = expected.to_lowercase().encode_utf16().collect();
        assert!(interface_path(&valid).is_err());
        valid.push(0);
        assert_eq!(interface_path(&valid).unwrap(), expected);
        assert!(interface_path(&[0]).is_err());
        assert!(interface_path(&[0xd800, 0]).is_err());
        assert!(interface_path(&"unrelated device\0".encode_utf16().collect::<Vec<_>>()).is_err());
    }
}
