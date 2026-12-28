// SPDX-License-Identifier: GPL-2.0-or-later
//! Read-only libusb feasibility probe. It never claims or detaches an interface.

use std::ffi::c_void;
use std::io;
use std::path::Path;

#[repr(C)]
#[derive(Default)]
struct Descriptor {
    length: u8,
    descriptor_type: u8,
    usb_version: u16,
    device_class: u8,
    device_subclass: u8,
    device_protocol: u8,
    max_packet_size: u8,
    vendor: u16,
    product: u16,
    device_version: u16,
    manufacturer_index: u8,
    product_index: u8,
    serial_index: u8,
    configurations: u8,
}

#[link(name = "usb-1.0")]
unsafe extern "C" {
    fn libusb_init(ctx: *mut *mut c_void) -> libc::c_int;
    fn libusb_exit(ctx: *mut c_void);
    fn libusb_get_device_list(ctx: *mut c_void, list: *mut *mut *mut c_void) -> libc::ssize_t;
    fn libusb_free_device_list(list: *mut *mut c_void, unref_devices: libc::c_int);
    fn libusb_get_device_descriptor(dev: *mut c_void, desc: *mut Descriptor) -> libc::c_int;
    fn libusb_get_bus_number(dev: *mut c_void) -> u8;
    fn libusb_get_device_address(dev: *mut c_void) -> u8;
    fn libusb_open(dev: *mut c_void, handle: *mut *mut c_void) -> libc::c_int;
    fn libusb_close(handle: *mut c_void);
    fn libusb_kernel_driver_active(
        handle: *mut c_void,
        interface_number: libc::c_int,
    ) -> libc::c_int;
}

struct Context(*mut c_void);
impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: libusb_init succeeded and this context is released once.
        unsafe { libusb_exit(self.0) };
    }
}

struct DeviceList(*mut *mut c_void);
impl Drop for DeviceList {
    fn drop(&mut self) {
        // SAFETY: this list came from libusb_get_device_list and is released once.
        unsafe { libusb_free_device_list(self.0, 1) };
    }
}

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this handle came from libusb_open and is released once.
        unsafe { libusb_close(self.0) };
    }
}

fn known_receiver(product: u16) -> bool {
    matches!(product, 0x02e6 | 0x02fe | 0x02f9 | 0x091e)
}

fn bulk_endpoints(descriptors: &[u8]) -> io::Result<Vec<u8>> {
    let mut endpoints = Vec::new();
    let mut interface_zero = false;
    let mut offset = 0;
    while offset < descriptors.len() {
        let record = descriptors.get(offset..).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "descriptor offset outside buffer",
            )
        })?;
        if record.len() < 2 || record[0] < 2 || usize::from(record[0]) > record.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid USB descriptor length",
            ));
        }
        let record = &record[..usize::from(record[0])];
        match record[1] {
            4 if record.len() >= 4 => interface_zero = record[2] == 0 && record[3] == 0,
            5 if interface_zero && record.len() >= 4 && record[3] & 3 == 2 => {
                endpoints.push(record[2]);
            }
            _ => {}
        }
        offset += record.len();
    }
    Ok(endpoints)
}

fn sysfs_probe(root: &Path) -> io::Result<()> {
    let mut found = 0;
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let Ok(vendor) = std::fs::read_to_string(path.join("idVendor")) else {
            continue;
        };
        let Ok(product) = std::fs::read_to_string(path.join("idProduct")) else {
            continue;
        };
        if vendor.trim() != "045e" {
            continue;
        }
        let Ok(pid) = u16::from_str_radix(product.trim(), 16) else {
            continue;
        };
        if !known_receiver(pid) {
            continue;
        }
        let descriptors = std::fs::read(path.join("descriptors"))?;
        let endpoints = bulk_endpoints(&descriptors)?;
        let name = entry.file_name();
        let interface = root.join(format!("{}:1.0", name.to_string_lossy()));
        let driver = std::fs::read_link(interface.join("driver"))
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "none".into());
        let bus = std::fs::read_to_string(path.join("busnum"))?;
        let address = std::fs::read_to_string(path.join("devnum"))?;
        let endpoint_list = endpoints
            .iter()
            .map(|endpoint| format!("{endpoint:02x}"))
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "045e:{pid:04x} bus={} address={} driver={driver} bulk_endpoints={endpoint_list}",
            bus.trim(),
            address.trim()
        );
        found += 1;
    }
    if found == 0 {
        println!("No official Xbox Wireless receiver found");
    }
    Ok(())
}

fn libusb_probe() -> io::Result<()> {
    let mut ctx = std::ptr::null_mut();
    // SAFETY: libusb_init writes one context pointer to valid storage.
    let result = unsafe { libusb_init(&raw mut ctx) };
    if result != 0 {
        return Err(io::Error::other(format!("libusb_init failed: {result}")));
    }
    let _ctx = Context(ctx);
    let mut list = std::ptr::null_mut();
    // SAFETY: ctx is live; list points to valid storage for the returned array.
    let count = unsafe { libusb_get_device_list(ctx, &raw mut list) };
    if count < 0 {
        return Err(io::Error::other(format!(
            "libusb_get_device_list failed: {count}"
        )));
    }
    let _list = DeviceList(list);
    let mut matched = 0;
    for index in 0..count as usize {
        // SAFETY: libusb guarantees count pointers in the returned device list.
        let device = unsafe { *list.add(index) };
        let mut desc = Descriptor::default();
        // SAFETY: device belongs to the live list; desc is valid writable storage.
        if unsafe { libusb_get_device_descriptor(device, &raw mut desc) } != 0 {
            continue;
        }
        if desc.vendor != 0x045e || !known_receiver(desc.product) {
            continue;
        }
        matched += 1;
        // SAFETY: device belongs to the live list.
        let (bus, address) = unsafe {
            (
                libusb_get_bus_number(device),
                libusb_get_device_address(device),
            )
        };
        let mut handle = std::ptr::null_mut();
        // SAFETY: libusb_open writes a handle or error and does not claim the interface.
        let open_result = unsafe { libusb_open(device, &raw mut handle) };
        let bound = if open_result == 0 {
            let _handle = Handle(handle);
            // SAFETY: handle is live; 0 is the receiver interface to inspect.
            let status = unsafe { libusb_kernel_driver_active(handle, 0) };
            match status {
                1 => "yes".to_string(),
                0 => "no".to_string(),
                _ => format!("unknown ({status})"),
            }
        } else {
            format!("unknown (open error {open_result})")
        };
        println!(
            "045e:{:04x} bus={bus} address={address} kernel_driver={bound}",
            desc.product
        );
    }
    if matched == 0 {
        println!("No official Xbox Wireless receiver found");
    }
    Ok(())
}

fn main() -> io::Result<()> {
    match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => libusb_probe(),
        [flag] if flag == "--sysfs" => sysfs_probe(Path::new("/sys/bus/usb/devices")),
        [flag] if flag == "--help" => {
            println!("Usage: ruxone-usb-probe [--sysfs]");
            Ok(())
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: ruxone-usb-probe [--sysfs]",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_descriptor_layout_matches_libusb() {
        assert_eq!(std::mem::size_of::<Descriptor>(), 18);
        assert!(known_receiver(0x02fe));
        assert!(!known_receiver(0x0b13));
    }

    #[test]
    fn rejects_truncated_descriptors() {
        assert!(bulk_endpoints(&[7, 5, 0x84]).is_err());
    }

    #[test]
    fn selects_bulk_endpoints_from_interface_zero() {
        let descriptors = [
            9, 4, 0, 0, 1, 0xff, 0xff, 0xff, 0, 7, 5, 0x84, 2, 0, 2, 0, 9, 4, 1, 0, 1, 0xff, 0xff,
            0xff, 0, 7, 5, 0x81, 2, 0, 2, 0,
        ];
        assert_eq!(bulk_endpoints(&descriptors).ok(), Some(vec![0x84]));
    }
}
