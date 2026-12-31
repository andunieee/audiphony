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

use crate::{car, engine::Engine, player::Command};

/// The background refresh and the app can share a process, and the database opens only once.
static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
/// Given by another app before there was an engine.
static EARLY: Mutex<Option<String>> = Mutex::new(None);
static DARK: AtomicBool = AtomicBool::new(false);

thread_local! {
    static DARK_STATE: Cell<Option<State<bool>>> = const { Cell::new(None) };
}

pub fn engine_in(dir: &Path) -> anyhow::Result<Engine> {
    let mut engine = ENGINE.lock().unwrap();
    if let Some(engine) = &*engine {
        return Ok(engine.clone());
    }
    let engine = engine.insert(Engine::start(dir)?);
    if let Some(text) = EARLY.lock().unwrap().take() {
        engine.open_shared(&text);
    }
    Ok(engine.clone())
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
pub extern "system" fn Java_dev_audiphony_app_MainActivity_nativeSetDark(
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

pub fn with_app<T>(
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

/// The icon to have on the home screen once the app is left.
pub fn set_icon(name: &str) {
    with_app(|env, app| {
        let name = env.new_string(name)?;
        env.call_method(
            app,
            jni_str!("setIcon"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[(&name).into()],
        )?;
        Ok(())
    });
}

pub fn on_wifi() -> bool {
    with_app(|env, app| {
        env.call_method(app, jni_str!("onWifi"), jni_sig!("()Z"), &[])?
            .z()
    })
    .unwrap_or(true)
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
pub extern "system" fn Java_dev_audiphony_app_App_nativeInstall<'local>(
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
pub extern "system" fn Java_dev_audiphony_app_RefreshJob_nativeRefresh<'local>(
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

/// Blocks until the downloads are done, for the job not to end before them.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_audiphony_app_RefreshJob_nativeFinishDownloads(
    _env: *mut c_void,
    _class: *mut c_void,
) {
    let engine = ENGINE.lock().unwrap().clone();
    if let Some(engine) = engine {
        engine.finish_downloads();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_audiphony_app_App_nativeNetworkChanged(
    _env: *mut c_void,
    _this: *mut c_void,
    on_wifi: jni::sys::jboolean,
) {
    if let Some(engine) = ENGINE.lock().unwrap().as_ref() {
        engine.network_changed(on_wifi as u8 != 0);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_audiphony_app_MainActivity_nativeOpen<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _this: JObject<'local>,
    text: JString<'local>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let text = text.try_to_string(env)?;
        let engine = ENGINE.lock().unwrap();
        match engine.as_ref() {
            Some(engine) => engine.open_shared(&text),
            None => *EARLY.lock().unwrap() = Some(text),
        }
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// A line of `plays\tid\ttitle\tdetail\tcover` for each thing at a place of the library.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_audiphony_app_PlaybackService_nativeBrowse<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    dir: JString<'local>,
    at: JString<'local>,
) -> JString<'local> {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<JString<'local>> {
        let (dir, at) = (dir.try_to_string(env)?, at.try_to_string(env)?);
        let listed = engine_in(Path::new(&dir)).and_then(|engine| {
            let items = car::browse(&engine, &at)?.into_iter().map(|item| {
                let cover = engine.cover(item.cover.as_deref()).unwrap_or_default();
                let clean = |text: String| text.replace(['\t', '\n', '\r'], " ");
                format!(
                    "{}\t{}\t{}\t{}\t{}",
                    item.plays,
                    item.id,
                    clean(item.title),
                    clean(item.detail),
                    cover.display()
                )
            });
            Ok(items.collect::<Vec<_>>().join("\n"))
        });
        let listed = listed.unwrap_or_else(|e| {
            log::error!("nothing to browse: {e:#}");
            String::new()
        });
        env.new_string(listed)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// Plays an item of [`car::browse`], or what fits the words, or goes on if there is neither.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_audiphony_app_PlaybackService_nativePlay<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    dir: JString<'local>,
    item: JString<'local>,
    words: JString<'local>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let dir = dir.try_to_string(env)?;
        let (item, words) = (item.try_to_string(env)?, words.try_to_string(env)?);
        let played = engine_in(Path::new(&dir)).and_then(|engine| {
            let command = if let Some(id) = car::episode_at(&item) {
                Command::Play(id)
            } else if words.trim().is_empty() {
                Command::Toggle
            } else if let Some(id) = car::find(&engine, &words)? {
                Command::Play(id)
            } else {
                return Ok(());
            };
            engine.player().send(command);
            Ok(())
        });
        if let Err(e) = played {
            log::error!("cannot play for the car: {e:#}");
        }
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

/// The user is looking at the app, so nothing in it is news.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_audiphony_app_MainActivity_nativeForgetNews(
    _env: *mut c_void,
    _this: *mut c_void,
) {
    if let Some(engine) = ENGINE.lock().unwrap().as_ref() {
        engine.take_news();
    }
}
