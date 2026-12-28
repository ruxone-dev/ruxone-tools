// SPDX-License-Identifier: GPL-2.0-or-later
//! Developer-only evdev test screen. It deliberately talks to the public
//! Linux input interface, so it works with any driver.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const EV_FF: u16 = 0x15;
const FF_RUMBLE: u16 = 0x50;
const MAX_NOTE_BYTES: usize = 512;
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn request_exit(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

struct SigintGuard(libc::sigaction);

impl SigintGuard {
    fn install() -> io::Result<Self> {
        INTERRUPTED.store(false, Ordering::Relaxed);
        // SAFETY: both action structures are valid and sigaction copies the old handler.
        let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
        let mut previous = unsafe { std::mem::zeroed::<libc::sigaction>() };
        action.sa_sigaction = request_exit as *const () as usize;
        // SAFETY: action's signal mask is initialized before installation.
        unsafe { libc::sigemptyset(&raw mut action.sa_mask) };
        // SAFETY: SIGINT is valid and both pointers refer to initialized storage.
        if unsafe { libc::sigaction(libc::SIGINT, &raw const action, &raw mut previous) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(previous))
    }
}

impl Drop for SigintGuard {
    fn drop(&mut self) {
        // SAFETY: the saved action was returned by sigaction for SIGINT.
        unsafe { libc::sigaction(libc::SIGINT, &raw const self.0, std::ptr::null_mut()) };
    }
}

fn read_note_line(
    interrupted: &AtomicBool,
    mut read_byte: impl FnMut(&mut [u8; 1]) -> io::Result<usize>,
) -> io::Result<String> {
    let mut bytes = Vec::with_capacity(MAX_NOTE_BYTES);
    let mut too_long = false;
    loop {
        if interrupted.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
        }
        let mut byte = [0];
        match read_byte(&mut byte) {
            Ok(0) => break,
            Ok(_) if bytes.len() < MAX_NOTE_BYTES => bytes.push(byte[0]),
            Ok(_) => too_long = true,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if interrupted.load(Ordering::Relaxed) {
                    return Err(error);
                }
                continue;
            }
            Err(error) => return Err(error),
        }
        if byte[0] == b'\n' {
            break;
        }
    }
    if too_long {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "note is too long",
        ));
    }
    let note = String::from_utf8(bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(note.trim().to_string())
}

struct NonblockingFd {
    fd: libc::c_int,
    flags: libc::c_int,
}

impl NonblockingFd {
    fn new(fd: libc::c_int) -> io::Result<Self> {
        // SAFETY: F_GETFL and F_SETFL operate on the open stdin descriptor.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { fd, flags })
    }
}

impl Drop for NonblockingFd {
    fn drop(&mut self) {
        // SAFETY: restore the descriptor flags saved when this guard was created.
        unsafe { libc::fcntl(self.fd, libc::F_SETFL, self.flags) };
    }
}

fn read_note_byte(
    fd: libc::c_int,
    interrupted: &AtomicBool,
    byte: &mut [u8; 1],
) -> io::Result<usize> {
    loop {
        if interrupted.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
        }
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: pollfd is a valid pollfd array of one element.
        let ready = unsafe { libc::poll(&raw mut pollfd, 1, 100) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if ready == 0 {
            continue;
        }
        if interrupted.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
        }
        // SAFETY: fd is open and byte points to one writable byte. The caller
        // keeps fd nonblocking so input disappearing after poll cannot block.
        let count = unsafe { libc::read(fd, byte.as_mut_ptr().cast(), 1) };
        if count >= 0 {
            return Ok(count as usize);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::WouldBlock && error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputEvent {
    time: libc::timeval,
    kind: u16,
    code: u16,
    value: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputId {
    bus: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct EffectData([u8; 32]);

#[repr(C)]
struct FfEffect {
    kind: u16,
    id: i16,
    direction: u16,
    trigger: [u16; 2],
    replay: [u16; 2],
    data: EffectData,
}

fn iow(kind: u8, number: u8, size: usize) -> libc::c_ulong {
    ((1u64 << 30) | ((size as u64) << 16) | ((kind as u64) << 8) | number as u64) as libc::c_ulong
}

fn ior(kind: u8, number: u8, size: usize) -> libc::c_ulong {
    ((2u64 << 30) | ((size as u64) << 16) | ((kind as u64) << 8) | number as u64) as libc::c_ulong
}

struct Terminal {
    original: libc::termios,
    raw: libc::termios,
}

impl Terminal {
    fn raw() -> io::Result<Self> {
        // SAFETY: tcgetattr writes a termios value to a valid stack pointer.
        let mut original = unsafe { std::mem::zeroed::<libc::termios>() };
        // SAFETY: stdin is a valid file descriptor while the program runs.
        if unsafe { libc::tcgetattr(0, &raw mut original) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = original;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO);
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: raw points to a fully initialized termios value.
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { original, raw })
    }

    fn read_note(&self) -> io::Result<String> {
        // SAFETY: both termios values were read or derived from this terminal.
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw const self.original) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            print!("\x1b[?25h\nNote for selected pad (empty cancels): ");
            io::stdout().flush()?;
            let _nonblocking = NonblockingFd::new(0)?;
            read_note_line(&INTERRUPTED, |byte| read_note_byte(0, &INTERRUPTED, byte))
        })();
        // SAFETY: raw was derived from a valid termios value for this terminal.
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw const self.raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        result
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: stdin remains open until process exit; restoring is best effort.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw const self.original) };
        let _ = io::stdout().write_all(b"\x1b[?25h\x1b[0m\n");
    }
}

struct Device {
    session_id: u32,
    identity: InputId,
    key: DeviceKey,
    name: String,
    file: File,
    writable: bool,
    rumble_effect_id: Option<i16>,
    keys: BTreeMap<u16, bool>,
    axes: BTreeMap<u16, i32>,
    last_event_ms: u128,
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(id) = self.rumble_effect_id {
            let stop = InputEvent {
                time: libc::timeval {
                    tv_sec: 0,
                    tv_usec: 0,
                },
                kind: EV_FF,
                code: id as u16,
                value: 0,
            };
            // SAFETY: input_event is a repr(C) plain data structure of the kernel ABI size.
            let raw = unsafe {
                std::slice::from_raw_parts(
                    (&raw const stop).cast::<u8>(),
                    std::mem::size_of::<InputEvent>(),
                )
            };
            let _ = self.file.write_all(raw);
            // SAFETY: EVIOCRMFF accepts an effect ID associated with this file.
            unsafe {
                libc::ioctl(
                    self.file.as_raw_fd(),
                    iow(b'E', 0x81, std::mem::size_of::<libc::c_int>()),
                    libc::c_ulong::from(id as u16),
                );
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct DeviceKey {
    node: PathBuf,
    dev: u64,
    ino: u64,
}

struct Candidate {
    key: DeviceKey,
    name: String,
}

fn device_key(node: PathBuf) -> io::Result<DeviceKey> {
    let metadata = std::fs::metadata(&node)?;
    Ok(DeviceKey {
        node,
        dev: metadata.dev(),
        ino: metadata.ino(),
    })
}

fn reconcile(current: &[(u32, DeviceKey)], found: &[DeviceKey]) -> (Vec<u32>, Vec<DeviceKey>) {
    let removed = current
        .iter()
        .filter(|(_, key)| !found.contains(key))
        .map(|(id, _)| *id)
        .collect();
    let added = found
        .iter()
        .filter(|key| !current.iter().any(|(_, old)| old == *key))
        .cloned()
        .collect();
    (removed, added)
}

fn selected_index(ids: &[u32], selected_id: Option<u32>) -> usize {
    selected_id
        .and_then(|id| ids.iter().position(|current| *current == id))
        .unwrap_or(0)
}

fn discover(include_xone: bool) -> io::Result<Vec<Candidate>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/sys/class/input")? {
        let entry = entry?;
        let id = entry.file_name();
        let id = id.to_string_lossy();
        if !id.starts_with("event") || !id[5..].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(name) = std::fs::read_to_string(entry.path().join("device/name")) else {
            continue;
        };
        let name = name.trim().to_string();
        if name.to_ascii_lowercase().contains("ruxone")
            || (include_xone && name == "Microsoft Xbox Controller")
        {
            let node = Path::new("/dev/input").join(id.as_ref());
            if let Ok(key) = device_key(node) {
                found.push(Candidate { key, name });
            }
        }
    }
    found.sort_by(|a, b| a.key.node.cmp(&b.key.node));
    Ok(found)
}

fn open_device(session_id: u32, key: DeviceKey, name: String) -> io::Result<Device> {
    let (file, writable) = match OpenOptions::new().read(true).write(true).open(&key.node) {
        Ok(file) => (file, true),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            (OpenOptions::new().read(true).open(&key.node)?, false)
        }
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if (metadata.dev(), metadata.ino()) != (key.dev, key.ino) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "event node changed during open",
        ));
    }
    let fd = file.as_raw_fd();
    // SAFETY: fcntl only updates flags for this valid open file descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is valid and F_SETFL accepts the existing flags plus O_NONBLOCK.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut identity = InputId::default();
    // SAFETY: EVIOCGID writes the fixed-size input_id to a valid stack pointer.
    if unsafe {
        libc::ioctl(
            fd,
            ior(b'E', 0x02, std::mem::size_of::<InputId>()),
            &raw mut identity,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Device {
        session_id,
        identity,
        key,
        name,
        file,
        writable,
        rumble_effect_id: None,
        keys: BTreeMap::new(),
        axes: BTreeMap::new(),
        last_event_ms: 0,
    })
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn record(capture: &mut Option<File>, line: &str) -> io::Result<()> {
    if let Some(file) = capture {
        writeln!(file, "{line}")?;
    }
    Ok(())
}

fn note_record(ms: u128, device: u32) -> String {
    format!("{{\"ms\":{ms},\"device\":{device},\"note\":\"[redacted]\"}}")
}

fn open_capture(path: impl AsRef<Path>) -> io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
}

fn is_device_gone(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENODEV | libc::ENXIO | libc::EIO)
    )
}

fn read_events(
    device: &mut Device,
    start: Instant,
    capture: &mut Option<File>,
) -> io::Result<bool> {
    let mut bytes = [0u8; std::mem::size_of::<InputEvent>() * 32];
    loop {
        match device.file.read(&mut bytes) {
            Ok(0) => return Ok(false),
            Ok(length) => {
                if length % std::mem::size_of::<InputEvent>() != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "partial evdev event",
                    ));
                }
                for raw in bytes[..length]
                    .as_chunks::<{ std::mem::size_of::<InputEvent>() }>()
                    .0
                {
                    // SAFETY: the kernel returned a complete input_event byte sequence.
                    let event =
                        unsafe { std::ptr::read_unaligned(raw.as_ptr().cast::<InputEvent>()) };
                    device.last_event_ms = start.elapsed().as_millis();
                    match event.kind {
                        EV_KEY => {
                            device.keys.insert(event.code, event.value != 0);
                        }
                        EV_ABS => {
                            device.axes.insert(event.code, event.value);
                        }
                        _ => {}
                    }
                    if event.kind == EV_KEY || event.kind == EV_ABS {
                        record(
                            capture,
                            &format!(
                                "{{\"ms\":{},\"device\":{},\"type\":{},\"code\":{},\"value\":{}}}",
                                device.last_event_ms,
                                device.session_id,
                                event.kind,
                                event.code,
                                event.value
                            ),
                        )?;
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(true),
            Err(error) if is_device_gone(&error) => return Ok(false),
            Err(error) => return Err(error),
        }
    }
}

fn rumble(device: &mut Device) -> io::Result<()> {
    if !device.writable {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "device opened read-only",
        ));
    }
    let mut effect = FfEffect {
        kind: FF_RUMBLE,
        id: device.rumble_effect_id.unwrap_or(-1),
        direction: 0,
        trigger: [0, 0],
        replay: [250, 0],
        data: EffectData([0; 32]),
    };
    effect.data.0[..4].copy_from_slice(&[0xff, 0x7f, 0xff, 0x7f]);
    // SAFETY: EVIOCSFF reads and writes a valid ff_effect with the kernel ABI layout.
    if unsafe {
        libc::ioctl(
            device.file.as_raw_fd(),
            iow(b'E', 0x80, 48),
            &raw mut effect,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    device.rumble_effect_id = Some(effect.id);
    let play = InputEvent {
        time: libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        },
        kind: EV_FF,
        code: effect.id as u16,
        value: 1,
    };
    // SAFETY: input_event is a repr(C) plain data structure of the correct ABI size.
    let raw = unsafe {
        std::slice::from_raw_parts(
            (&raw const play).cast::<u8>(),
            std::mem::size_of::<InputEvent>(),
        )
    };
    device.file.write_all(raw)
}

fn key_name(code: u16) -> &'static str {
    match code {
        0x130 => "A",
        0x131 => "B",
        0x133 => "X",
        0x134 => "Y",
        0x136 => "LB",
        0x137 => "RB",
        0x13a => "Select",
        0x13b => "Start",
        0x13c => "Guide",
        0x13d => "L3",
        0x13e => "R3",
        0xa7 => "Share",
        _ => "Other",
    }
}

fn axis_name(code: u16) -> &'static str {
    match code {
        0 => "LX",
        1 => "LY",
        2 => "LT",
        3 => "RX",
        4 => "RY",
        5 => "RT",
        16 => "D-pad X",
        17 => "D-pad Y",
        _ => "Other",
    }
}

fn render(devices: &[Device], selected: usize, capture: bool, message: &str) -> io::Result<()> {
    println!(
        "\x1b[?25l\x1b[H\x1b[2Jruxone controller test  |  1/2 select  r rumble  p pass  f fail  n note  q quit"
    );
    println!(
        "Capture: {}   {message}",
        if capture { "on" } else { "off" }
    );
    if devices.is_empty() {
        println!("No matching input devices. Check driver and permissions.");
    }
    for (index, device) in devices.iter().enumerate() {
        println!(
            "\n{} #{} {} ({})  last event {} ms",
            if index == selected { ">" } else { " " },
            device.session_id,
            device.name,
            device.key.node.display(),
            device.last_event_ms
        );
        print!("  pressed:");
        for (&code, &pressed) in &device.keys {
            if pressed {
                print!(" {}[{}]", key_name(code), code);
            }
        }
        println!();
        print!("  axes:");
        for (&code, &value) in &device.axes {
            print!(" {}[{}]={}", axis_name(code), code, value);
        }
        println!();
    }
    io::stdout().flush()
}

fn main() -> io::Result<()> {
    let mut include_xone = false;
    let mut capture_path = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--include-xone" => include_xone = true,
            "--capture" => {
                capture_path = Some(args.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "--capture needs a file path")
                })?);
            }
            "--help" => {
                println!("Usage: ruxone-controller-test [--include-xone] [--capture FILE.jsonl]");
                return Ok(());
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unknown argument: {arg}"),
                ));
            }
        }
    }
    let mut capture = match capture_path {
        Some(path) => Some(open_capture(path)?),
        None => None,
    };
    let _sigint = SigintGuard::install()?;
    let terminal = Terminal::raw()?;
    let start = Instant::now();
    let mut devices = Vec::<Device>::new();
    let mut next_session_id = 1u32;
    let mut selected_id = None;
    let mut message = String::new();
    let mut last_scan = Instant::now() - Duration::from_secs(2);
    loop {
        if INTERRUPTED.load(Ordering::Relaxed) {
            break;
        }
        if last_scan.elapsed() >= Duration::from_secs(1) {
            if let Ok(found) = discover(include_xone) {
                let current: Vec<_> = devices
                    .iter()
                    .map(|device| (device.session_id, device.key.clone()))
                    .collect();
                let found_keys: Vec<_> = found
                    .iter()
                    .map(|candidate| candidate.key.clone())
                    .collect();
                let (removed, added) = reconcile(&current, &found_keys);
                let mut index = 0;
                while index < devices.len() {
                    if !removed.contains(&devices[index].session_id) {
                        index += 1;
                    } else {
                        record(
                            &mut capture,
                            &format!(
                                "{{\"ms\":{},\"event\":\"disconnected\",\"device\":{}}}",
                                start.elapsed().as_millis(),
                                devices[index].session_id
                            ),
                        )?;
                        devices.remove(index);
                    }
                }
                for candidate in found {
                    if added.contains(&candidate.key) {
                        match open_device(next_session_id, candidate.key, candidate.name) {
                            Ok(device) => {
                                record(
                                    &mut capture,
                                    &format!(
                                        "{{\"ms\":{},\"event\":\"connected\",\"device\":{},\"bus\":{},\"vendor\":{},\"product\":{}}}",
                                        start.elapsed().as_millis(),
                                        device.session_id,
                                        device.identity.bus,
                                        device.identity.vendor,
                                        device.identity.product
                                    ),
                                )?;
                                next_session_id += 1;
                                devices.push(device);
                            }
                            Err(error) => message = format!("open failed: {error}"),
                        }
                    }
                }
                if !devices
                    .iter()
                    .any(|device| Some(device.session_id) == selected_id)
                {
                    selected_id = devices.first().map(|device| device.session_id);
                }
            }
            last_scan = Instant::now();
        }
        let mut index = 0;
        while index < devices.len() {
            if read_events(&mut devices[index], start, &mut capture)? {
                index += 1;
            } else {
                record(
                    &mut capture,
                    &format!(
                        "{{\"ms\":{},\"event\":\"disconnected\",\"device\":{}}}",
                        start.elapsed().as_millis(),
                        devices[index].session_id
                    ),
                )?;
                devices.remove(index);
            }
        }
        if !devices
            .iter()
            .any(|device| Some(device.session_id) == selected_id)
        {
            selected_id = devices.first().map(|device| device.session_id);
        }
        let selected = selected_index(
            &devices
                .iter()
                .map(|device| device.session_id)
                .collect::<Vec<_>>(),
            selected_id,
        );
        render(&devices, selected, capture.is_some(), &message)?;
        let mut fds = [libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        }];
        // SAFETY: fds is a valid, mutable pollfd array.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 1, 100) };
        if ready < 0 {
            if INTERRUPTED.load(Ordering::Relaxed) {
                break;
            }
            return Err(io::Error::last_os_error());
        }
        if INTERRUPTED.load(Ordering::Relaxed) {
            break;
        }
        if ready == 0 {
            continue;
        }
        let mut input = [0u8; 1];
        if io::stdin().read(&mut input)? == 0 {
            continue;
        }
        match input[0] {
            b'q' => break,
            b'1'..=b'9' => {
                selected_id = devices
                    .get(usize::from(input[0] - b'1'))
                    .map(|device| device.session_id)
                    .or(selected_id);
            }
            b'r' if !devices.is_empty() => {
                message = match rumble(&mut devices[selected]) {
                    Ok(()) => "rumble requested".into(),
                    Err(error) => format!("rumble failed: {error}"),
                };
            }
            b'p' | b'f' if !devices.is_empty() => {
                let result = if input[0] == b'p' { "pass" } else { "fail" };
                message = format!("marked {result} for #{}", devices[selected].session_id);
                record(
                    &mut capture,
                    &format!(
                        "{{\"ms\":{},\"device\":{},\"result\":{}}}",
                        start.elapsed().as_millis(),
                        devices[selected].session_id,
                        json_string(result)
                    ),
                )?;
            }
            b'n' if !devices.is_empty() => match terminal.read_note() {
                Ok(note) if !note.is_empty() => {
                    record(
                        &mut capture,
                        &note_record(start.elapsed().as_millis(), devices[selected].session_id),
                    )?;
                    message = format!("note for #{}: {note}", devices[selected].session_id);
                }
                Ok(_) => message = "note canceled".into(),
                Err(error) => message = format!("note failed: {error}"),
            },
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn effect_layout_matches_linux_abi() {
        assert_eq!(std::mem::size_of::<FfEffect>(), 48);
        assert_eq!(std::mem::size_of::<InputEvent>(), 24);
    }

    #[test]
    fn escapes_note_text() {
        assert_eq!(json_string("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn note_input_is_bounded_and_drains_oversized_line() -> io::Result<()> {
        let interrupted = AtomicBool::new(false);
        let input = format!("{}\nnext\n", "a".repeat(MAX_NOTE_BYTES));
        let mut cursor = Cursor::new(input.into_bytes());
        assert!(matches!(
            read_note_line(&interrupted, |byte| cursor.read(byte)),
            Err(error) if error.kind() == io::ErrorKind::InvalidInput
        ));
        assert_eq!(
            read_note_line(&interrupted, |byte| cursor.read(byte))?,
            "next"
        );

        let mut exact = Cursor::new("a".repeat(MAX_NOTE_BYTES).into_bytes());
        assert_eq!(
            read_note_line(&interrupted, |byte| exact.read(byte))?.len(),
            MAX_NOTE_BYTES
        );
        Ok(())
    }

    #[test]
    fn note_input_interrupts_while_draining_oversized_line() -> io::Result<()> {
        let mut fds = [0; 2];
        // SAFETY: fds points to storage for the two descriptors returned by pipe2.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: pipe2 returned two owned descriptors.
        let reader = unsafe { File::from_raw_fd(fds[0]) };
        let mut writer = unsafe { File::from_raw_fd(fds[1]) };
        writer.write_all(&vec![b'a'; MAX_NOTE_BYTES + 1])?;
        let interrupted = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(20));
                interrupted.store(true, Ordering::Relaxed);
            });
            assert!(matches!(
                read_note_line(&interrupted, |byte| {
                    read_note_byte(reader.as_raw_fd(), &interrupted, byte)
                }),
                Err(error) if error.kind() == io::ErrorKind::Interrupted
            ));
        });
        Ok(())
    }

    #[test]
    fn same_event_node_reused_gets_new_session() {
        let old = DeviceKey {
            node: PathBuf::from("/dev/input/event3"),
            dev: 1,
            ino: 10,
        };
        let replacement = DeviceKey {
            ino: 11,
            ..old.clone()
        };
        let second = DeviceKey {
            node: PathBuf::from("/dev/input/event4"),
            dev: 1,
            ino: 12,
        };
        let (removed, added) = reconcile(
            &[(1, old), (2, second.clone())],
            &[replacement.clone(), second],
        );
        assert_eq!(removed, vec![1]);
        assert_eq!(added, vec![replacement]);
    }

    #[test]
    fn selected_session_stays_on_its_pad_across_inventory_changes() {
        assert_eq!(selected_index(&[1, 2], Some(2)), 1);
        assert_eq!(selected_index(&[2], Some(2)), 0);
        assert_eq!(selected_index(&[3, 2], Some(2)), 1);
        assert_eq!(selected_index(&[3, 2], Some(1)), 0);
    }

    #[test]
    fn capture_file_is_private_even_with_permissive_umask() -> io::Result<()> {
        let path = std::env::temp_dir().join(format!(
            "ruxone-capture-test-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let file = open_capture(&path)?;
        let mode = file.metadata()?.permissions().mode() & 0o777;
        std::fs::remove_file(path)?;
        assert_eq!(mode, 0o600);
        Ok(())
    }

    #[test]
    fn note_capture_contains_no_free_text() {
        let record = note_record(12, 2);
        assert_eq!(record, "{\"ms\":12,\"device\":2,\"note\":\"[redacted]\"}");
    }

    #[test]
    fn unplug_errors_remove_only_the_affected_device() {
        for code in [libc::ENODEV, libc::ENXIO, libc::EIO] {
            assert!(is_device_gone(&io::Error::from_raw_os_error(code)));
        }
        assert!(!is_device_gone(&io::Error::from_raw_os_error(libc::EACCES)));
    }

    #[test]
    fn cleanup_stops_each_effect_on_its_own_file() -> io::Result<()> {
        let mut paths = Vec::new();
        for (session_id, effect_id) in [(1, 7), (2, 11)] {
            let path = std::env::temp_dir().join(format!(
                "ruxone-ff-test-{}-{session_id}",
                std::process::id()
            ));
            let file = OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .open(&path)?;
            let key = device_key(path.clone())?;
            drop(Device {
                session_id,
                identity: InputId::default(),
                key,
                name: String::new(),
                file,
                writable: true,
                rumble_effect_id: Some(effect_id),
                keys: BTreeMap::new(),
                axes: BTreeMap::new(),
                last_event_ms: 0,
            });
            let bytes = std::fs::read(&path)?;
            assert_eq!(bytes.len(), std::mem::size_of::<InputEvent>());
            // SAFETY: the file contains one complete input_event written by Device::drop.
            let event = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<InputEvent>()) };
            assert_eq!(
                (event.kind, event.code, event.value),
                (EV_FF, effect_id as u16, 0)
            );
            paths.push(path);
        }
        for path in paths {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }
}
