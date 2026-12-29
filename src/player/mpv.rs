//! The desktop's player: libmpv, loaded when first needed so the app runs and builds without it.

use std::{
    ffi::{CStr, CString, c_char, c_double, c_int, c_void},
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::Instant,
};

use super::{Backend, Track, Update};

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
}

const EVENT_SHUTDOWN: c_int = 1;
const EVENT_START_FILE: c_int = 6;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PROPERTY_CHANGE: c_int = 22;
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;
const END_FILE_EOF: c_int = 0;
const END_FILE_ERROR: c_int = 4;

type Handle = *mut c_void;
type Callback = unsafe extern "C" fn(*mut c_void);

struct Lib {
    _lib: libloading::Library,
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    observe_property: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    command: unsafe extern "C" fn(Handle, *mut *const c_char) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, c_double) -> *mut MpvEvent,
    set_wakeup_callback: unsafe extern "C" fn(Handle, Option<Callback>, *mut c_void),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    terminate_destroy: unsafe extern "C" fn(Handle),
}

const LIB_NAMES: &[&str] = &[
    "libmpv.so.2",
    "libmpv.so",
    "libmpv.2.dylib",
    "libmpv.dylib",
    "/opt/homebrew/lib/libmpv.dylib",
    "/usr/local/lib/libmpv.dylib",
    "libmpv-2.dll",
    "mpv-2.dll",
];

impl Lib {
    fn load() -> Result<Lib, String> {
        let lib = LIB_NAMES
            .iter()
            .find_map(|name| unsafe { libloading::Library::new(name) }.ok())
            .ok_or_else(|| "Playing needs mpv (libmpv), which is not installed.".to_owned())?;
        macro_rules! sym {
            ($name:literal) => {
                *unsafe { lib.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|e| format!("this libmpv is too old: {e}"))?
            };
        }
        Ok(Lib {
            create: sym!("mpv_create"),
            initialize: sym!("mpv_initialize"),
            set_option_string: sym!("mpv_set_option_string"),
            set_property: sym!("mpv_set_property"),
            observe_property: sym!("mpv_observe_property"),
            command: sym!("mpv_command"),
            wait_event: sym!("mpv_wait_event"),
            set_wakeup_callback: sym!("mpv_set_wakeup_callback"),
            error_string: sym!("mpv_error_string"),
            terminate_destroy: sym!("mpv_terminate_destroy"),
            _lib: lib,
        })
    }

    fn error(&self, code: c_int) -> String {
        unsafe { CStr::from_ptr((self.error_string)(code)) }
            .to_string_lossy()
            .into_owned()
    }
}

fn lib() -> Result<&'static Lib, String> {
    static LIB: OnceLock<Result<Lib, String>> = OnceLock::new();
    LIB.get_or_init(Lib::load).as_ref().map_err(Clone::clone)
}

enum Wake {
    Load(u64, Track),
    Seek(u64),
    Speed(f64),
    Boost(u8),
    Pause(bool),
    Stop,
    Events,
}

unsafe extern "C" fn wake_events(tx: *mut c_void) {
    let _ = unsafe { &*(tx as *const mpsc::Sender<Wake>) }.send(Wake::Events);
}

/// Gets the ticket of the load an update is about.
pub type Told = Box<dyn Fn(u64, Update) + Send>;

pub struct Mpv {
    tx: mpsc::Sender<Wake>,
    clock: Arc<Mutex<Clock>>,
}

/// Where playback was when mpv last said.
struct Clock {
    at: Option<(f64, Instant)>,
    duration: Option<f64>,
    paused: bool,
    speed: f64,
}

impl Default for Clock {
    fn default() -> Self {
        Clock {
            at: None,
            duration: None,
            paused: false,
            speed: 1.,
        }
    }
}

impl Clock {
    fn now(&self) -> Option<f64> {
        let (secs, when) = self.at?;
        let ran = if self.paused {
            0.
        } else {
            when.elapsed().as_secs_f64() * self.speed
        };
        Some(secs + ran)
    }
}

impl Mpv {
    pub fn start(told: Told) -> Result<Mpv, String> {
        let lib = lib()?;
        let (tx, rx) = mpsc::channel();
        let wake = tx.clone();
        let clock = Arc::new(Mutex::new(Clock::default()));
        let told_clock = clock.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("mpv".into())
            .spawn(move || {
                let wake = Box::into_raw(Box::new(wake));
                let worker = match Worker::new(lib, wake, told, told_clock) {
                    Ok(worker) => worker,
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                worker.run(rx);
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|e| e.to_string())??;
        Ok(Mpv { tx, clock })
    }
}

impl Backend for Mpv {
    fn announce(&self, _: u64, _: Track) {
        self.stop();
    }

    fn load(&self, ticket: u64, track: Track) {
        {
            let mut clock = self.clock.lock().unwrap();
            (clock.at, clock.duration) = (None, None);
        }
        self.set_speed(track.speed);
        self.set_boost(track.boost_db);
        let _ = self.tx.send(Wake::Load(ticket, track));
    }

    fn seek(&self, ms: u64) {
        self.clock.lock().unwrap().at = Some((ms as f64 / 1000., Instant::now()));
        let _ = self.tx.send(Wake::Seek(ms));
    }

    fn position(&self) -> Option<u64> {
        let secs = self.clock.lock().unwrap().now()?;
        Some((secs.max(0.) * 1000.) as u64)
    }

    fn duration(&self) -> Option<u64> {
        let secs = self.clock.lock().unwrap().duration?;
        Some((secs * 1000.) as u64)
    }

    fn set_speed(&self, speed: f64) {
        let mut clock = self.clock.lock().unwrap();
        clock.at = clock.now().map(|secs| (secs, Instant::now()));
        clock.speed = speed;
        drop(clock);
        let _ = self.tx.send(Wake::Speed(speed));
    }

    fn set_boost(&self, db: u8) {
        let _ = self.tx.send(Wake::Boost(db));
    }

    fn pause(&self, paused: bool) {
        let _ = self.tx.send(Wake::Pause(paused));
    }

    fn stop(&self) {
        let _ = self.tx.send(Wake::Stop);
    }
}

struct Worker {
    lib: &'static Lib,
    mpv: Handle,
    wake: *mut mpsc::Sender<Wake>,
    told: Told,
    clock: Arc<Mutex<Clock>>,
}

impl Worker {
    fn new(
        lib: &'static Lib,
        wake: *mut mpsc::Sender<Wake>,
        told: Told,
        clock: Arc<Mutex<Clock>>,
    ) -> Result<Worker, String> {
        let mpv = unsafe { (lib.create)() };
        if mpv.is_null() {
            drop(unsafe { Box::from_raw(wake) });
            return Err("mpv could not start".into());
        }
        let worker = Worker {
            lib,
            mpv,
            wake,
            told,
            clock,
        };
        for (name, value) in [
            ("video", "no"),
            ("vo", "null"),
            ("audio-display", "no"),
            ("idle", "yes"),
            ("keep-open", "no"),
            ("ytdl", "no"),
            ("input-default-bindings", "no"),
            ("osc", "no"),
            ("ao", if cfg!(test) { "null" } else { "" }),
            ("audio-client-name", "Podmaster"),
            ("user-agent", crate::USER_AGENT),
            (
                "stream-lavf-o",
                "reconnect=1,reconnect_streamed=1,reconnect_delay_max=5",
            ),
        ] {
            let (name, value) = (CString::new(name).unwrap(), CString::new(value).unwrap());
            unsafe { (lib.set_option_string)(mpv, name.as_ptr(), value.as_ptr()) };
        }
        let code = unsafe { (lib.initialize)(mpv) };
        if code < 0 {
            return Err(format!("mpv could not start: {}", lib.error(code)));
        }
        unsafe {
            (lib.observe_property)(mpv, 0, c"pause".as_ptr(), FORMAT_FLAG);
            (lib.observe_property)(mpv, 0, c"time-pos".as_ptr(), FORMAT_DOUBLE);
            (lib.observe_property)(mpv, 0, c"duration".as_ptr(), FORMAT_DOUBLE);
            (lib.set_wakeup_callback)(mpv, Some(wake_events), wake as *mut c_void);
        }
        Ok(worker)
    }

    fn run(self, rx: mpsc::Receiver<Wake>) {
        let (mut playing, mut loading) = (0, 0);
        while let Ok(wake) = rx.recv() {
            match wake {
                Wake::Load(ticket, track) => {
                    loading = ticket;
                    let start = if track.start_ms > 0 {
                        seconds(track.start_ms)
                    } else {
                        "none".into()
                    };
                    self.set_string("start", &start);
                    self.command(ticket, &["loadfile", &track.source, "replace"]);
                    self.set_flag("pause", false);
                }
                Wake::Pause(paused) => self.set_flag("pause", paused),
                Wake::Seek(ms) => self.command(0, &["seek", &seconds(ms), "absolute+exact"]),
                Wake::Speed(speed) => self.set_double("speed", speed),
                Wake::Boost(0) => self.set_string("af", ""),
                Wake::Boost(db) => self.set_string(
                    "af",
                    &format!("lavfi=[volume={db}dB,alimiter=level=disabled]"),
                ),
                Wake::Stop => {
                    (loading, playing) = (0, 0);
                    self.command(0, &["stop"]);
                }
                Wake::Events => {
                    if !self.events(&mut playing, loading) {
                        return;
                    }
                }
            }
        }
    }

    /// False once mpv shut down.
    fn events(&self, playing: &mut u64, loading: u64) -> bool {
        loop {
            let event = unsafe { &*(self.lib.wait_event)(self.mpv, 0.) };
            match event.event_id {
                0 => return true,
                EVENT_SHUTDOWN => return false,
                EVENT_START_FILE => *playing = loading,
                EVENT_FILE_LOADED => (self.told)(*playing, Update::Loaded),
                EVENT_END_FILE if !event.data.is_null() => {
                    let end = unsafe { &*(event.data as *const MpvEventEndFile) };
                    if *playing == 0 || *playing != loading {
                        continue;
                    }
                    let ticket = std::mem::take(playing);
                    match end.reason {
                        END_FILE_EOF => (self.told)(ticket, Update::Ended),
                        END_FILE_ERROR => (self.told)(
                            ticket,
                            Update::Failed(format!(
                                "Could not play it: {}",
                                self.lib.error(end.error)
                            )),
                        ),
                        _ => {}
                    }
                }
                EVENT_PROPERTY_CHANGE if !event.data.is_null() => {
                    let prop = unsafe { &*(event.data as *const MpvEventProperty) };
                    let name = unsafe { CStr::from_ptr(prop.name) };
                    if name == c"pause" && prop.format == FORMAT_FLAG && !prop.data.is_null() {
                        let paused = unsafe { *(prop.data as *const c_int) } != 0;
                        let mut clock = self.clock.lock().unwrap();
                        clock.at = clock.now().map(|secs| (secs, Instant::now()));
                        clock.paused = paused;
                    } else if name == c"time-pos" {
                        let secs = (prop.format == FORMAT_DOUBLE && !prop.data.is_null())
                            .then(|| unsafe { *(prop.data as *const c_double) });
                        self.clock.lock().unwrap().at = secs.map(|s| (s, Instant::now()));
                    } else if name == c"duration" {
                        self.clock.lock().unwrap().duration = (prop.format == FORMAT_DOUBLE
                            && !prop.data.is_null())
                        .then(|| unsafe { *(prop.data as *const c_double) });
                    }
                }
                _ => {}
            }
        }
    }

    fn command(&self, ticket: u64, args: &[&str]) {
        let args: Vec<CString> = args.iter().filter_map(|a| CString::new(*a).ok()).collect();
        let mut ptrs: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let code = unsafe { (self.lib.command)(self.mpv, ptrs.as_mut_ptr()) };
        if code < 0 {
            (self.told)(ticket, Update::Failed(self.lib.error(code)));
        }
    }

    fn set_string(&self, name: &str, value: &str) {
        let (name, value) = (CString::new(name).unwrap(), CString::new(value).unwrap());
        let mut ptr = value.as_ptr();
        let code = unsafe {
            (self.lib.set_property)(
                self.mpv,
                name.as_ptr(),
                FORMAT_STRING,
                &mut ptr as *mut *const c_char as *mut c_void,
            )
        };
        if code < 0 {
            log::warn!("mpv refused {name:?} {value:?}: {}", self.lib.error(code));
        }
    }

    fn set_double(&self, name: &str, value: f64) {
        let name = CString::new(name).unwrap();
        let mut value: c_double = value;
        unsafe {
            (self.lib.set_property)(
                self.mpv,
                name.as_ptr(),
                FORMAT_DOUBLE,
                &mut value as *mut c_double as *mut c_void,
            )
        };
    }

    fn set_flag(&self, name: &str, on: bool) {
        let name = CString::new(name).unwrap();
        let mut value: c_int = on.into();
        unsafe {
            (self.lib.set_property)(
                self.mpv,
                name.as_ptr(),
                FORMAT_FLAG,
                &mut value as *mut c_int as *mut c_void,
            )
        };
    }
}

fn seconds(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

impl Drop for Worker {
    fn drop(&mut self) {
        unsafe {
            (self.lib.set_wakeup_callback)(self.mpv, None, std::ptr::null_mut());
            (self.lib.terminate_destroy)(self.mpv);
            drop(Box::from_raw(self.wake));
        }
    }
}
