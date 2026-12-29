//! Bridge between `MainActivity` and the app.

use std::{
    cell::Cell,
    ffi::c_void,
    path::Path,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use freya::prelude::{LaunchHandle, RendererContext, State, WritableUtils, use_state};
use jni::{
    Env, EnvUnowned, JavaVM, jni_sig, jni_str,
    objects::{JClass, JObject, JString},
    refs::Global,
    strings::JNIStr,
};
use winit::platform::android::activity::AndroidApp;

static APP: OnceLock<AndroidApp> = OnceLock::new();
static HANDLE: OnceLock<LaunchHandle> = OnceLock::new();
/// The `App`, which is there even without an activity.
static JAVA_APP: OnceLock<Global<JObject<'static>>> = OnceLock::new();

use crate::engine::Engine;

/// The background refresh and the app can share a process, and the database opens only once.
static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
static DARK: AtomicBool = AtomicBool::new(false);

thread_local! {
    static DARK_STATE: Cell<Option<State<bool>>> = const { Cell::new(None) };
}

pub fn engine_in(dir: &Path) -> anyhow::Result<Engine> {
    let mut engine = ENGINE.lock().unwrap();
    if let Some(engine) = &*engine {
        return Ok(engine.clone());
    }
    Ok(engine.insert(Engine::start(dir)?).clone())
}

pub fn install_app(app: AndroidApp) {
    let _ = APP.set(app);
}

pub fn install_handle(handle: LaunchHandle) {
    let _ = HANDLE.set(handle);
}

pub fn data_dir() -> Option<std::path::PathBuf> {
    APP.get()?.internal_data_path()
}

/// Runs `callback` on the renderer thread, where Freya state can be mutated.
pub fn post_to_ui(callback: impl FnOnce(&mut RendererContext) + 'static) {
    if let Some(handle) = HANDLE.get() {
        let _ = handle.post_callback(callback);
    }
}

pub fn with_activity<T>(
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    let app = APP.get()?;
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut _) };
    let result = vm.attach_current_thread(|env| {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr() as *mut _) };
        let result = call(env, &activity);
        if result.is_err() {
            env.exception_clear();
        }
        result
    });
    result
        .inspect_err(|e: &jni::errors::Error| log::error!("calling the activity: {e}"))
        .ok()
}

/// Calls the `()V` method `method` of `MainActivity`.
pub fn call_activity(method: &'static JNIStr) {
    with_activity(|env, activity| {
        env.call_method(activity, method, jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// Whether the system is in dark mode: winit does not tell on Android.
pub fn use_dark() -> bool {
    let state = use_state(|| DARK.load(Ordering::Relaxed));
    DARK_STATE.set(Some(state));
    state()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_podmaster_app_MainActivity_nativeSetDark(
    _env: *mut c_void,
    _this: *mut c_void,
    dark: jni::sys::jboolean,
) {
    let dark = dark as u8 != 0;
    DARK.store(dark, Ordering::Relaxed);
    post_to_ui(move |_| {
        if let Some(mut state) = DARK_STATE.get() {
            state.set_if_modified(dark);
        }
    });
}

fn with_app<T>(
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    let app = JAVA_APP.get()?;
    let vm = JavaVM::singleton().ok()?;
    let result = vm.attach_current_thread(|env| {
        let result = call(env, app);
        if result.is_err() {
            env.exception_describe();
            env.exception_clear();
        }
        result
    });
    result
        .inspect_err(|e: &jni::errors::Error| log::error!("calling the app: {e}"))
        .ok()
}

/// The name of a folder, then a line of `address\tmodified ms\tsize\tname` for each file.
pub fn list_folder(folder: &str) -> Option<String> {
    with_app(|env, app| {
        let folder = env.new_string(folder)?;
        let listing = env.call_method(
            app,
            jni_str!("listFolder"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
            &[(&folder).into()],
        )?;
        env.cast_local::<JString>(listing.l()?)?.try_to_string(env)
    })
}

pub fn open_document(address: &str) -> Option<std::fs::File> {
    let descriptor = with_app(|env, app| {
        let address = env.new_string(address)?;
        env.call_method(
            app,
            jni_str!("openDocument"),
            jni_sig!("(Ljava/lang/String;)I"),
            &[(&address).into()],
        )?
        .i()
    })?;
    Some(unsafe { std::os::fd::FromRawFd::from_raw_fd(descriptor) })
}

/// Runs `yt-dlp`, unpacked and up to date.
pub fn yt_dlp() -> Option<std::process::Command> {
    let dirs = with_app(|env, app| {
        let dirs = env.call_method(
            app,
            jni_str!("prepareYtDlp"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?;
        env.cast_local::<JString>(dirs.l()?)?.try_to_string(env)
    })?;
    let mut dirs = dirs.lines();
    let (programs, files, cache) = (dirs.next()?, dirs.next()?, dirs.next()?);
    let python = format!("{files}/packages/python/usr");
    let mut command = std::process::Command::new(format!("{programs}/libpython.so"));
    command
        .arg(format!("{files}/yt-dlp/yt-dlp"))
        .arg("--no-cache-dir")
        .arg(format!("--js-runtimes=quickjs:{programs}/libqjs.so"))
        .env("LD_LIBRARY_PATH", format!("{python}/lib"))
        .env("SSL_CERT_FILE", format!("{python}/etc/tls/cert.pem"))
        .env("PYTHONHOME", &python)
        .env("HOME", &python)
        .env("TMPDIR", cache);
    Some(command)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_podmaster_app_App_nativeInstall<'local>(
    mut unowned_env: EnvUnowned<'local>,
    app: JObject<'local>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        env.get_java_vm()?;
        let _ = JAVA_APP.set(env.new_global_ref(app)?);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// Gives the new episodes to notify of, one per line.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_podmaster_app_RefreshJob_nativeRefresh<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    dir: JString<'local>,
) -> JString<'local> {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<JString<'local>> {
        let dir = dir.try_to_string(env)?;
        let news = match engine_in(Path::new(&dir)) {
            Ok(engine) => engine.refresh_in_background(),
            Err(e) => {
                log::error!("no refresh in the background: {e:#}");
                vec![]
            }
        };
        env.new_string(news.join("\n"))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// The user is looking at the app, so nothing in it is news.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_podmaster_app_MainActivity_nativeForgetNews(
    _env: *mut c_void,
    _this: *mut c_void,
) {
    if let Some(engine) = ENGINE.lock().unwrap().as_ref() {
        engine.take_news();
    }
}
