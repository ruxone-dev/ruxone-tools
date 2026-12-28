// SPDX-License-Identifier: GPL-2.0-or-later
//! Read-only development check for a locally supplied firmware file.

use std::io;
use std::path::PathBuf;

use ruxone_firmware::{FirmwareImage, MAX_IMAGE_SIZE, PinnedImage};
use ruxone_session::device::sha256;

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: ruxone-firmware-inspect FILE",
        )
    })?;
    if args.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected exactly one firmware path",
        ));
    }
    let path = PathBuf::from(path);
    if std::fs::metadata(&path)?.len() > MAX_IMAGE_SIZE as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "firmware image exceeds size limit",
        ));
    }
    let bytes = std::fs::read(path)?;
    let image = FirmwareImage::parse(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    println!(
        "ILM={} DLM={} chunks={} build_version={} firmware_version={}",
        image.ilm.len(),
        image.dlm.len(),
        image.chunks().count(),
        image.build_version,
        image.firmware_version
    );
    match PinnedImage::by_sha256(&sha256(&bytes)) {
        Some(pinned) => println!("pinned image of receiver 045e:{:04x}", pinned.product_id),
        None => println!("not a pinned image"),
    }
    Ok(())
}
