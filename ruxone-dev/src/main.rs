// SPDX-License-Identifier: GPL-2.0-or-later
//! Repeatable developer loop for Microsoft's Xbox Wireless receivers.
//!
//! Developer-only; not part of the driver package. Intended for a test
//! VM with the receiver passed through, where a failed run is recovered by rerunning, reattaching or replugging. It never
//! detaches a kernel driver: the claim fails if one owns interface 0.
//!
//! Every register access, MCU command and IVB request is appended to an
//! owner-only log with millisecond timestamps. Firmware bytes are never logged.
//! The receiver, session and input code is the ruxone-us runtime
//! (`ruxone-session`, `ruxone-uinput`); this tool adds the research
//! commands and prints each event.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ruxone_controller::{Features, Gamepad};
use ruxone_mt76::MtIo;
use ruxone_mt76::client::{self, Led};
use ruxone_mt76::radio::{self, Radio};
use ruxone_session::device::{
    DMA_ADDR, DMA_LEN, FirmwareFile, Logged, RF_PATCH, classify, drain_all, find_receiver, hex,
    reg_name,
};
use ruxone_session::log::{Log, SharedLog, shared};
use ruxone_session::rec;
use ruxone_session::runtime::{
    Owned, Session, cleanup, handle, install_signal_handler, interrupted, listen, redact,
};
use ruxone_transport_usb::UsbSession;
use ruxone_uinput as input;

const USAGE: &str = "usage: ruxone-dev [--log PATH] COMMAND
  state                     read DMA_ADDR, DMA_LEN, RF_PATCH and classify cold/warm
  load FIRMWARE [--allow-warm | --reset] [--unpinned]
                            cold: upload ILM/DLM, RF patch, IVB, reopen, poll DMA_ADDR bit 0
                            warm (only with --allow-warm): RF patch, IVB, reopen, poll bit 31
                            --reset on a warm receiver: stop RX, drain, reset the WLAN block
                            and the MCU to ROM, then upload in full (mainline/xonedo sequence)
                            the image must match the receiver's pinned SHA-256 unless --unpinned
  radio [--pair] [--scan | --channel N|auto [--prefer N]] [--scan-flag] [--confirm] [--windows-like]
        [--no-uinput] [SECONDS]
                            --windows-like: also write Windows' beacon slot offsets and
                            template frames (0xd000/0xd200/0xd400); without the templates a
                            cold receiver does not beacon.
                            --scan-flag: re-send the pinned channel once with the table's scan
                            byte (experiment). --confirm: number MCU commands and wait for
                            the firmware's answer (300 ms, 1 s for a scan channel switch;
                            3 tries).
                            with firmware running: xone radio init (channels, MAC, beacon),
                            optionally enable pairing, then listen, decode and answer events
                            (default 30 s). --scan rotates channels every 2 s while pairing
                            with no client, as xone does. --channel N (802.11 number, e.g.
                            40) replaces the power-based choice and stays there. Auto surveys
                            channel load with confirmed commands and Windows-like templates.
                            --prefer N sets the auto preference (default 165).
                            Pairing ends after 60 s; on exit
                            pairing is disabled, client slots cleared, the LED turned off and
                            RX/TX and the beacon stopped.
                            It cannot tell Microsoft's firmware from another
                            resident image; run `load` after a replug first.
                            Each authenticated controller gets a uinput gamepad
                            (named Microsoft Xbox Controller; needs /dev/uinput, usually root),
                            removed when it leaves and at exit; --no-uinput: log input only.
                            The pad takes FF_RUMBLE and FF_PERIODIC effects (xone mapping: strong -> left,
                            weak -> right motor, 0..100) and sends GIP rumble (cmd 0x09).
  pad-selftest [SECONDS]    no receiver needed: create a Series S-like uinput pad and send
                            synthetic input every second (default 20 s), then remove it;
                            prints the rumble packets it would send for FF requests
  rumble [DEVICE] [STRONG WEAK [MS]]
                            play one FF_RUMBLE effect on a pad (default: the only pad
                            ruxone-dev created; 0xffff 0xffff 1000 ms), then stop and erase
                            it, as a game would; run beside `radio` or `pad-selftest`
  evdev [DEVICE [SECONDS]]  without DEVICE: list the gamepads ruxone-dev created; with
                            /dev/input/eventN: print its identity, capabilities and axis
                            ranges, then its events (default 60 s), like evtest
  replay SCRIPT [--confirm] [SECONDS]
                            with firmware running: run a register/MCU script, then listen
                            (default 30 s) and stop RX/TX and the beacon on exit. One step
                            per line: `w ADDR VALUE` (register write, ADDR may carry the CFG
                            bit 0x40000000), `r ADDR` (read and print), `c CMD HEX` (MCU
                            command and payload), `p MS` (pause, IN endpoints kept read);
                            `#` starts a comment. Numbers are hex with 0x. For comparing
                            against a reference capture of the same receiver; scripts hold
                            the receiver address: keep them private. Do not read 0xa800
                            before radio init (it wedged a cold receiver).
  poll [SECONDS]            read the command and WLAN IN endpoints (default 10 s), decode
  watch [SECONDS]           read-only: sample FCE_DMA_ADDR every 50 ms, report changes (default 10 s)

--log PATH must not exist; --log /dev/null discards the log.
The log holds receiver and nearby device MAC addresses and raw frame bytes:
keep it private (ruxone-dev-*.log is git-ignored).";

fn receiver() -> Result<u16, String> {
    find_receiver().ok_or_else(|| "no Xbox Wireless receiver on the USB bus".into())
}

fn open(log: &SharedLog) -> Result<(Logged<UsbSession>, u32), String> {
    ruxone_session::device::open(log, receiver()?)
}

fn state(log: &SharedLog) -> Result<(), String> {
    let (mut io, dma) = open(log)?;
    let mut read = |address| {
        io.read_register(address)
            .map_err(|e| format!("read {} failed: {e:?}", reg_name(address)))
    };
    let len = read(DMA_LEN)?;
    let rf = read(RF_PATCH)?;
    println!("FCE_DMA_ADDR={dma:#010x} FCE_DMA_LEN={len:#010x} RF_PATCH={rf:#010x}");
    println!("{}", classify(dma));
    Ok(())
}

fn load(
    log: &SharedLog,
    firmware: &Path,
    allow_warm: bool,
    unpinned: bool,
    reset: bool,
) -> Result<(), String> {
    let firmware = FirmwareFile::read(
        firmware,
        receiver()?,
        unpinned,
        "; pass --unpinned to override",
        log,
    )?;
    ruxone_session::device::load(log, &firmware, allow_warm, reset).map(|_| ())
}

/// One `replay` script step.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Step {
    Write(u32, u32),
    Read(u32),
    Command(u8, Vec<u8>),
    Pause(Duration),
}

const REPLAY_MAX_STEPS: usize = 20_000;
const REPLAY_MAX_PAYLOAD: usize = 1024;
const REPLAY_MAX_PAUSE: Duration = Duration::from_secs(10);
const REPLAY_MAX_BYTES: u64 = 4 << 20;

/// `0x` followed by 1 to 8 hex digits; no sign, no other characters.
fn parse_hex32(s: &str) -> Option<u32> {
    let digits = s.strip_prefix("0x")?;
    if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

/// Strict, bounded parser for `replay` scripts; errors name the line.
fn parse_script(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let bad = || format!("script line {}: cannot parse {line:?}", n + 1);
        let words: Vec<&str> = line.split_whitespace().collect();
        let step = match words.as_slice() {
            ["w", a, v] => Step::Write(
                parse_hex32(a).ok_or_else(bad)?,
                parse_hex32(v).ok_or_else(bad)?,
            ),
            ["r", a] => Step::Read(parse_hex32(a).ok_or_else(bad)?),
            ["c", cmd, payload] => {
                let cmd = parse_hex32(cmd)
                    .filter(|c| (1..0x80).contains(c))
                    .ok_or_else(bad)?;
                // ASCII hex digits only: also keeps the byte slicing below on
                // character boundaries and rejects `+`, which from_str_radix
                // would accept.
                if payload.len() % 2 != 0
                    || payload.len() / 2 > REPLAY_MAX_PAYLOAD
                    || !payload.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(bad());
                }
                let bytes = (0..payload.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&payload[i..i + 2], 16))
                    .collect::<Result<Vec<u8>, _>>()
                    .map_err(|_| bad())?;
                Step::Command(cmd as u8, bytes)
            }
            ["p", ms] => {
                let ms = ms.parse::<u64>().map_err(|_| bad())?;
                let pause = Duration::from_millis(ms);
                if pause > REPLAY_MAX_PAUSE {
                    return Err(bad());
                }
                Step::Pause(pause)
            }
            _ => return Err(bad()),
        };
        if steps.len() == REPLAY_MAX_STEPS {
            return Err(format!("script longer than {REPLAY_MAX_STEPS} steps"));
        }
        steps.push(step);
    }
    Ok(steps)
}

fn replay(log: &SharedLog, script: &Path, confirm: bool, seconds: u64) -> Result<(), String> {
    let size = fs::metadata(script)
        .map_err(|e| format!("{}: {e}", script.display()))?
        .len();
    if size > REPLAY_MAX_BYTES {
        return Err(format!(
            "{}: larger than {REPLAY_MAX_BYTES} bytes",
            script.display()
        ));
    }
    let text = fs::read_to_string(script).map_err(|e| format!("{}: {e}", script.display()))?;
    let steps = parse_script(&text)?;
    let (mut io, dma) = open(log)?;
    if dma & 1 == 0 {
        return Err(format!(
            "FCE_DMA_ADDR={dma:#010x}: firmware not running; run `load` first"
        ));
    }
    io.confirm = confirm;
    rec!(
        log,
        "replay {} steps from {}",
        steps.len(),
        script.display()
    );
    let started = Instant::now();
    let result = (|| {
        for (i, step) in steps.iter().enumerate() {
            if interrupted() {
                return Err(String::from("interrupted"));
            }
            match step {
                Step::Write(address, value) => io.write_register(*address, *value),
                Step::Read(address) => io.read_register(*address).map(|value| {
                    println!("read {} = {value:#010x}", reg_name(*address));
                }),
                Step::Command(command, payload) => io.send_command(*command, payload),
                Step::Pause(duration) => {
                    io.pause(*duration);
                    Ok(())
                }
            }
            .map_err(|e| format!("step {} {step:?} failed: {e:?}", i + 1))?;
        }
        println!(
            "replayed {} steps in {} ms; listening {seconds} s",
            steps.len(),
            started.elapsed().as_millis()
        );
        io.drain = false;
        listen(
            &mut io,
            log,
            None::<&mut Session<input::Uinput>>,
            Some(Duration::from_secs(seconds)),
            &interrupted,
        )
    })();
    // Leave the receiver quiet: no RX/TX, normal filter, beacon timer off.
    if let Err(e) = radio::quiesce(&mut io) {
        rec!(log, "replay quiesce {e:?}");
    }
    let packets = result?;
    println!("{packets} packets");
    Ok(())
}

fn poll(log: &SharedLog, seconds: u64) -> Result<(), String> {
    let (mut io, _) = open(log)?;
    let packets = listen(
        &mut io,
        log,
        None::<&mut Session<input::Uinput>>,
        Some(Duration::from_secs(seconds)),
        &interrupted,
    )?;
    println!("{packets} packets in {seconds} s");
    Ok(())
}

fn watch(log: &SharedLog, seconds: u64) -> Result<(), String> {
    let (mut io, _) = open(log)?;
    let start = Instant::now();
    let mut last = None;
    let mut samples = 0usize;
    while start.elapsed() < Duration::from_secs(seconds) {
        let value = io
            .io
            .read_register(DMA_ADDR)
            .map_err(|e| format!("read failed: {e:?}"))?;
        samples += 1;
        if last != Some(value) {
            let ms = start.elapsed().as_millis();
            rec!(log, "watch FCE_DMA_ADDR = {value:#010x} at {ms} ms");
            println!("{ms:6} ms FCE_DMA_ADDR={value:#010x}");
            last = Some(value);
        }
        sleep(Duration::from_millis(50));
    }
    println!("{samples} samples in {seconds} s");
    Ok(())
}

fn radio_cmd(log: &SharedLog, options: RadioOptions) -> Result<(), String> {
    let RadioOptions {
        pair,
        scan,
        channel,
        scan_flag,
        confirm,
        windows_like,
        no_uinput,
        seconds,
    } = options;
    let uinput = !no_uinput;
    let auto = matches!(channel, Some(radio::ChannelMode::Auto { .. }));
    let fixed = match channel {
        Some(radio::ChannelMode::Fixed(number)) => radio::channel_index(number),
        _ => None,
    };
    let (mut io, dma) = open(log)?;
    if dma & 1 == 0 {
        return Err(format!(
            "FCE_DMA_ADDR={dma:#010x}: firmware not running; run `load` first"
        ));
    }
    io.confirm = confirm || auto;
    // A previous session may have left promiscuous RX and the beacon running.
    radio::quiesce(&mut io).map_err(|e| format!("quiesce failed: {e:?}"))?;
    let drained = drain_all(&mut io, log);
    rec!(log, "quiesce drained {drained} IN transfers before init");
    println!("quiesced; drained {drained} pending IN transfers");
    let started = Instant::now();
    let style = if windows_like || auto {
        radio::InitStyle::WindowsLike
    } else {
        radio::InitStyle::Xone
    };
    rec!(log, "radio init style {style:?}");
    let init = if let Some(mode @ radio::ChannelMode::Auto { .. }) = channel {
        radio::init_radio_with_mode(&mut io, mode)
    } else {
        radio::init_radio_with(&mut io, fixed, style)
    };
    let radio: Radio = match init {
        Ok(radio) => radio,
        Err(e) => {
            // Best effort: do not leave RX enabled with a stale filter.
            let _ = radio::quiesce(&mut io);
            let _ = client::set_led(&mut io, Led::Off);
            return Err(format!("radio init failed: {e:?}"));
        }
    };
    rec!(
        log,
        "radio chip={:#06x} fuse_address={:02x?} address={:02x?} channel={:#04x}",
        radio.chip_id,
        radio.fuse_address,
        radio.address,
        radio.current().index
    );
    println!(
        "radio init ok in {} ms: chip={:#06x} address={}",
        started.elapsed().as_millis(),
        radio.chip_id,
        redact(radio.address)
    );
    if let Some(survey) = &radio.survey {
        for row in survey.rows() {
            println!("{row}");
            rec!(log, "{row}");
        }
        println!(
            "selected channel {}; survey alternates: {:?}",
            radio.current().index,
            survey.alternates
        );
    }
    for (i, channel) in radio.channels.iter().enumerate() {
        let mark = if i == radio.channel {
            "  <- selected"
        } else {
            ""
        };
        println!(
            "  channel {:#04x} band={} bw={} power={:#04x}{mark}",
            channel.index, channel.band, channel.bandwidth, channel.power
        );
    }
    let mut session: Session<input::Uinput> = Session::new(radio, scan, uinput);
    session.radio_started(Instant::now());
    if auto {
        session.monitor_channel_load();
    }
    // Everything after a successful init runs in this closure, so cleanup
    // (pairing off, clients removed, LED off, quiesce) runs on every exit.
    let result = (|| {
        client::set_led(&mut io, Led::Off).map_err(|e| format!("led failed: {e:?}"))?;
        // From here every IN transfer goes through `listen`, so no event is
        // consumed by a post-command drain.
        io.drain = false;
        if scan_flag {
            let mut channel = session.radio.current();
            channel.scan = radio::CHANNELS[session.radio.channel].scan;
            radio::switch_channel(&mut io, &channel)
                .map_err(|e| format!("scan-flag switch failed: {e:?}"))?;
            rec!(
                log,
                "scan-flag switch to {:#04x} with scan={}",
                channel.index,
                channel.scan
            );
            println!(
                "re-sent channel {:#04x} with table scan byte {}",
                channel.index, channel.scan
            );
        }
        if pair {
            let action = handle(&mut io, log, &mut session, &Owned::PairingButton)?;
            println!("{action}");
        }
        println!(
            "listening {seconds} s{} (press the receiver button / controller pair button)",
            if scan {
                ", channel scan while pairing"
            } else {
                ""
            }
        );
        listen(
            &mut io,
            log,
            Some(&mut session),
            Some(Duration::from_secs(seconds)),
            &interrupted,
        )
    })();
    let (associations, repeats, still) = (
        session.associations,
        session.reassociations,
        session.clients.len(),
    );
    cleanup(&mut io, log, &mut session);
    let packets = result?;
    println!(
        "{packets} packets; {associations} association(s) during the run \
         ({repeats} repeated request(s) answered), {still} still associated at exit"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct RadioOptions {
    pair: bool,
    scan: bool,
    channel: Option<radio::ChannelMode>,
    /// Experiment: after init, switch once to the same channel with the
    /// channel table's `scan` byte (as the pairing scan does), no rotation.
    scan_flag: bool,
    /// Number MCU commands and wait for answers (mainline mt76 / xonedo).
    confirm: bool,
    /// Add the Windows differences adopted so far.
    windows_like: bool,
    /// Do not create uinput gamepads for authenticated controllers.
    no_uinput: bool,
    seconds: u64,
}

/// `load` flags `--allow-warm`, `--unpinned`, `--reset`, each at most once;
/// `--allow-warm` and `--reset` exclude each other.
fn load_flags(flags: &[&str]) -> Result<(bool, bool, bool), String> {
    let (mut warm, mut unpinned, mut reset) = (false, false, false);
    for flag in flags {
        match *flag {
            "--allow-warm" if !warm && !reset => warm = true,
            "--unpinned" if !unpinned => unpinned = true,
            "--reset" if !reset && !warm => reset = true,
            _ => return Err(USAGE.into()),
        }
    }
    Ok((warm, unpinned, reset))
}

/// `radio [--pair] [--scan | --channel N|auto [--prefer N]] [--scan-flag] [--confirm] [--windows-like]
/// [SECONDS]`, each at most once.
fn radio_args(args: &[&str]) -> Result<RadioOptions, String> {
    let (mut pair, mut scan, mut seconds, mut channel) = (false, false, None, None);
    let mut scan_flag = false;
    let mut prefer = None;
    let mut confirm = false;
    let mut windows_like = false;
    let mut no_uinput = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match *arg {
            "--pair" if !pair => pair = true,
            "--scan-flag" if !scan_flag => scan_flag = true,
            "--confirm" if !confirm => confirm = true,
            "--windows-like" if !windows_like => windows_like = true,
            "--no-uinput" if !no_uinput => no_uinput = true,
            "--scan" if !scan && channel.is_none() => scan = true,
            "--channel" if channel.is_none() && !scan => {
                let value = it.next().ok_or_else(|| String::from(USAGE))?;
                channel = Some(*value);
            }
            "--prefer" if prefer.is_none() => {
                prefer = Some(*it.next().ok_or_else(|| String::from(USAGE))?);
            }
            s if seconds.is_none() && !s.starts_with('-') => {
                seconds = Some(s.parse::<u64>().map_err(|_| String::from(USAGE))?);
            }
            _ => return Err(USAGE.into()),
        }
    }
    if channel.is_none() && prefer.is_some() {
        return Err("--prefer requires --channel auto".into());
    }
    let channel = channel
        .map(|value| radio::ChannelMode::parse(value, prefer))
        .transpose()?;
    Ok(RadioOptions {
        pair,
        scan,
        channel,
        scan_flag,
        confirm,
        windows_like,
        no_uinput,
        seconds: seconds.unwrap_or(30),
    })
}

/// `replay` flags: `--confirm` and SECONDS, each at most once.
fn replay_args(args: &[&str]) -> Result<(bool, u64), String> {
    let (mut confirm, mut seconds) = (false, None);
    for arg in args {
        match *arg {
            "--confirm" if !confirm => confirm = true,
            s if seconds.is_none() && !s.starts_with('-') => {
                seconds = Some(s.parse::<u64>().map_err(|_| String::from(USAGE))?);
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok((confirm, seconds.unwrap_or(30)))
}

/// Wall-clock time since the epoch, for matching the log against a capture.
fn wall_clock() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Unique per start: two runs in the same second differ in nanoseconds and pid.
fn default_log_name(wall: Duration, pid: u32) -> PathBuf {
    PathBuf::from(format!(
        "ruxone-dev-{}-{:09}-{pid}.log",
        wall.as_secs(),
        wall.subsec_nanos()
    ))
}

fn run(args: &[String]) -> Result<(), String> {
    let mut args = args.iter().map(String::as_str).peekable();
    let mut log_path = None;
    if args.peek() == Some(&"--log") {
        args.next();
        log_path = Some(PathBuf::from(args.next().ok_or(USAGE)?));
    }
    let command = args.next().ok_or(USAGE)?;
    let wall = wall_clock();
    let pid = std::process::id();
    let log_path = log_path.unwrap_or_else(|| default_log_name(wall, pid));
    let log = shared(Log::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?);
    rec!(
        log,
        "start ruxone-dev {command} pid={pid} wall={}.{:09}",
        wall.as_secs(),
        wall.subsec_nanos()
    );
    install_signal_handler(&[libc::SIGINT]);
    eprintln!("log: {}", log_path.display());
    let rest: Vec<&str> = args.collect();
    let seconds = |s: &str| s.parse::<u64>().map_err(|_| String::from(USAGE));
    let result = match (command, rest.as_slice()) {
        ("state", []) => state(&log),
        ("load", [firmware, flags @ ..]) => {
            load_flags(flags).and_then(|(warm, unpinned, reset)| {
                load(&log, Path::new(firmware), warm, unpinned, reset)
            })
        }
        ("poll", []) => poll(&log, 10),
        ("poll", [s]) => seconds(s).and_then(|s| poll(&log, s)),
        ("watch", []) => watch(&log, 10),
        ("watch", [s]) => seconds(s).and_then(|s| watch(&log, s)),
        ("radio", args) => radio_args(args).and_then(|o| radio_cmd(&log, o)),
        ("pad-selftest", []) => pad_selftest(&log, 20),
        ("pad-selftest", [s]) => seconds(s).and_then(|s| pad_selftest(&log, s)),
        ("rumble", args) => rumble_cmd(&log, args),
        ("evdev", []) => {
            let pads = input::list_gamepads();
            if pads.is_empty() {
                println!("no \"{}\" input device", ruxone_controller::DEVICE_NAME);
            }
            for (path, id) in pads {
                println!("{} {id}", path.display());
            }
            Ok(())
        }
        ("evdev", [path, rest @ ..]) => {
            let secs = match rest {
                [] => Ok(60),
                [s] => seconds(s),
                _ => Err(USAGE.into()),
            };
            secs.and_then(|s| {
                let stop = interrupted;
                let n = input::watch(Path::new(path), s, &stop)?;
                rec!(log, "evdev {path}: {n} events");
                println!("{n} events");
                Ok(())
            })
        }
        ("replay", [script, flags @ ..]) => {
            replay_args(flags).and_then(|(confirm, s)| replay(&log, Path::new(script), confirm, s))
        }
        _ => Err(USAGE.into()),
    };
    rec!(log, "end   {result:?}");
    result
}

/// Arguments of `rumble`: optional device, strong, weak, length in ms.
type RumbleArgs = (Option<PathBuf>, u16, u16, u16);

fn rumble_args(args: &[&str]) -> Result<RumbleArgs, String> {
    let (device, rest) = match args {
        [first, rest @ ..] if first.starts_with('/') => (Some(PathBuf::from(first)), rest),
        _ => (None, args),
    };
    let number = |text: &str| -> Result<u16, String> {
        let parsed = match text.strip_prefix("0x") {
            Some(digits) => u16::from_str_radix(digits, 16),
            None => text.parse(),
        };
        parsed.map_err(|_| format!("not a number 0..=65535: {text}"))
    };
    let (strong, weak, ms) = match rest {
        [] => (0xffff, 0xffff, 1000),
        [s, w] => (number(s)?, number(w)?, 1000),
        [s, w, ms] => (number(s)?, number(w)?, number(ms)?),
        _ => return Err(USAGE.into()),
    };
    // 0 would upload an endless effect and stop it at once; ff-core
    // rejects lengths above 0x7fff.
    if !(1..=0x7fff).contains(&ms) {
        return Err(format!("MS must be 1..=32767, not {ms}"));
    }
    Ok((device, strong, weak, ms))
}

/// `rumble [DEVICE] [STRONG WEAK [MS]]`: play one rumble effect on a pad.
fn rumble_cmd(log: &SharedLog, args: &[&str]) -> Result<(), String> {
    let (device, strong, weak, ms) = rumble_args(args)?;
    let device = match device {
        Some(device) => device,
        None => match input::list_gamepads().as_slice() {
            [(path, _)] => path.clone(),
            [] => {
                return Err(format!(
                    "no \"{}\" input device",
                    ruxone_controller::DEVICE_NAME
                ));
            }
            _ => return Err("several pads: name the DEVICE (see `evdev`)".into()),
        },
    };
    println!(
        "{}: rumble strong {strong:#06x} weak {weak:#06x} for {ms} ms",
        device.display()
    );
    let upload = input::rumble(&device, strong, weak, ms)?;
    rec!(
        log,
        "rumble {} strong {strong:#06x} weak {weak:#06x} {ms} ms, upload answered in {} us",
        device.display(),
        upload.as_micros()
    );
    println!("upload answered in {} us", upload.as_micros());
    Ok(())
}

/// Create a Series S-like uinput pad without any controller and feed it
/// synthetic reports once a second (A pressed/released, left stick right),
/// to check the uinput glue with `evdev` before a hardware run.
fn pad_selftest(log: &SharedLog, seconds: u64) -> Result<(), String> {
    let features = Features {
        share: true,
        dli: true,
        ..Features::default()
    };
    let mut pad = Gamepad::new(features);
    let id = input::DeviceId {
        vendor: 0x045e,
        product: 0x0b12,
        version: 0x0517,
    };
    let mut device = input::Uinput::create(id, &pad).map_err(|e| format!("uinput: {e}"))?;
    let node = device.event_node().map_or_else(
        || "(event node not found)".into(),
        |p| p.display().to_string(),
    );
    rec!(log, "pad-selftest created {node}");
    println!("created {node}; synthetic input for {seconds} s");
    for tick in 0..seconds {
        if interrupted() {
            break;
        }
        let mut report = [0u8; 44];
        if tick % 2 == 0 {
            report[0] = 1 << 4; // A
            report[6..8].copy_from_slice(&16384i16.to_le_bytes()); // LX
        }
        let changes = pad.input(&report).map_err(|e| format!("{e:?}"))?;
        device
            .emit(changes.as_slice())
            .map_err(|e| format!("uinput write: {e}"))?;
        println!("tick {tick}: {} change(s)", changes.as_slice().len());
        // Answer FF requests (e.g. `rumble` in another shell) for a second
        // and print the packet the radio loop would send (sequence 1).
        for _ in 0..100 {
            let (rumble, notes) = device
                .service_ff()
                .map_err(|e| format!("uinput read: {e}"))?;
            for note in notes {
                rec!(log, "pad-selftest {note}");
                println!("  {note}");
            }
            if let Some(rumble) = rumble {
                let mut out = [0u8; 16];
                let n = ruxone_protocol::encode_rumble(0, 1, rumble, &mut out)
                    .map_err(|e| format!("rumble: {e:?}"))?;
                rec!(log, "pad-selftest rumble packet {}", hex(&out[..n]));
                println!("  rumble packet {}", hex(&out[..n]));
                device.rumble_sent(rumble);
            }
            sleep(Duration::from_millis(10));
        }
    }
    drop(device);
    rec!(log, "pad-selftest removed {node}");
    println!("removed");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_log_names_differ_within_one_second() {
        let wall = Duration::new(1_796_131_026, 5);
        let a = default_log_name(wall, 100);
        assert_eq!(a, PathBuf::from("ruxone-dev-1796131026-000000005-100.log"));
        assert_ne!(a, default_log_name(wall, 101));
        assert_ne!(a, default_log_name(wall + Duration::from_nanos(1), 100));
    }

    #[test]
    fn parses_rumble_args() {
        assert_eq!(rumble_args(&[]), Ok((None, 0xffff, 0xffff, 1000)));
        assert_eq!(
            rumble_args(&["/dev/input/event5", "0x8000", "100", "250"]),
            Ok((Some(PathBuf::from("/dev/input/event5")), 0x8000, 100, 250))
        );
        assert!(rumble_args(&["300"]).is_err());
        assert!(rumble_args(&["1", "2", "0"]).is_err());
        assert!(rumble_args(&["1", "2", "40000"]).is_err());
        assert!(rumble_args(&["1", "2", "3", "4"]).is_err());
        assert!(rumble_args(&["0x10000", "0"]).is_err());
    }

    #[test]
    fn load_flags_are_strict() {
        assert_eq!(load_flags(&[]), Ok((false, false, false)));
        assert_eq!(
            load_flags(&["--reset", "--unpinned"]),
            Ok((false, true, true))
        );
        assert!(load_flags(&["--reset", "--allow-warm"]).is_err());
        assert!(load_flags(&["--reset", "--reset"]).is_err());
        assert!(load_flags(&["--bogus"]).is_err());
    }

    #[test]
    fn radio_arguments_are_strict() {
        let o = |pair, scan, channel, scan_flag, seconds| RadioOptions {
            pair,
            scan,
            channel,
            scan_flag,
            confirm: false,
            windows_like: false,
            no_uinput: false,
            seconds,
        };
        assert_eq!(radio_args(&["--confirm"]).map(|o| o.confirm), Ok(true));
        assert_eq!(
            radio_args(&["--channel", "165", "--windows-like"])
                .map(|o| (o.channel, o.windows_like)),
            Ok((Some(radio::ChannelMode::Fixed(165)), true))
        );
        assert_eq!(radio_args(&[]).map(|o| o.windows_like), Ok(false));
        assert!(radio_args(&["--windows-like", "--windows-like"]).is_err());
        assert_eq!(radio_args(&["--no-uinput"]).map(|o| o.no_uinput), Ok(true));
        assert!(radio_args(&["--no-uinput", "--no-uinput"]).is_err());
        assert_eq!(radio_args(&[]), Ok(o(false, false, None, false, 30)));
        assert_eq!(
            radio_args(&["--scan", "90", "--pair"]),
            Ok(o(true, true, None, false, 90))
        );
        assert_eq!(
            radio_args(&["--channel", "40", "--scan-flag", "60"]),
            Ok(o(
                false,
                false,
                Some(radio::ChannelMode::Fixed(40)),
                true,
                60
            ))
        );
        assert_eq!(
            radio_args(&["--channel", "auto", "--prefer", "48"]).map(|o| o.channel),
            Ok(Some(radio::ChannelMode::Auto { preferred: 48 }))
        );
        assert!(radio_args(&["--channel", "auto", "--scan"]).is_err());
        assert!(radio_args(&["--channel", "40", "--scan"]).is_err());
        assert!(radio_args(&["--channel", "52"]).is_err());
        assert!(radio_args(&["--channel", "40", "--prefer", "48"]).is_err());
        assert!(radio_args(&["--prefer", "48"]).is_err());
        assert!(radio_args(&["--channel"]).is_err());
        assert!(radio_args(&["10", "20"]).is_err());
        assert!(radio_args(&["--pair", "--pair"]).is_err());
        assert!(radio_args(&["--bogus"]).is_err());
        assert!(radio_args(&["x"]).is_err());
    }

    #[test]
    fn replay_script_parses_each_step_kind() {
        let text = "# header\n\
                    w 0x40000130 0x02063b3b\n\
                    r 0x041c  # BCN_OFFSET0\n\
                    \n\
                    c 0x08 1411410040060f00\n\
                    p 50\n";
        assert_eq!(
            parse_script(text),
            Ok(vec![
                Step::Write(0x4000_0130, 0x0206_3b3b),
                Step::Read(0x041c),
                Step::Command(0x08, vec![0x14, 0x11, 0x41, 0x00, 0x40, 0x06, 0x0f, 0x00]),
                Step::Pause(Duration::from_millis(50)),
            ])
        );
    }

    #[test]
    fn replay_script_rejects_malformed_and_oversized_steps() {
        for bad in [
            "w 0x1004",
            "w 1004 0x0",
            "w 0x1004 0x0 0x1",
            "c 0x00 00",
            "c 0x80 00",
            "c 0x08 abc",
            "c 0x08 zz",
            "p 10001",
            "p -1",
            "x 0x0",
            "c 0x08 a\u{e9}0",
            "c 0x08 +f",
            "w 0x+10 0x0",
            "w 0x 0x0",
            "r 0x100000000",
        ] {
            let error = parse_script(bad).err().unwrap_or_default();
            assert!(error.starts_with("script line 1:"), "{bad}: {error}");
        }
        let long = "c 0x08 ".to_string() + &"00".repeat(REPLAY_MAX_PAYLOAD + 1);
        assert!(parse_script(&long).is_err());
        let many = "p 0\n".repeat(REPLAY_MAX_STEPS + 1);
        assert!(parse_script(&many).is_err());
        assert_eq!(
            parse_script(&"p 0\n".repeat(REPLAY_MAX_STEPS)).map(|s| s.len()),
            Ok(REPLAY_MAX_STEPS)
        );
    }

    #[test]
    fn replay_arguments_are_strict() {
        assert_eq!(replay_args(&[]), Ok((false, 30)));
        assert_eq!(replay_args(&["--confirm", "60"]), Ok((true, 60)));
        assert_eq!(replay_args(&["5", "--confirm"]), Ok((true, 5)));
        assert!(replay_args(&["--confirm", "--confirm"]).is_err());
        assert!(replay_args(&["1", "2"]).is_err());
        assert!(replay_args(&["--pair"]).is_err());
    }
}
