//! Bridge between `MainActivity` and the app.

use std::{
    cell::Cell,
    ffi::c_void,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use freya::prelude::{LaunchHandle, RendererContext, State, WritableUtils, use_state};
use jni::{Env, JavaVM, jni_sig, objects::JObject, strings::JNIStr};
use winit::platform::android::activity::AndroidApp;

static APP: OnceLock<AndroidApp> = OnceLock::new();
static HANDLE: OnceLock<LaunchHandle> = OnceLock::new();

static DARK: AtomicBool = AtomicBool::new(false);

thread_local! {
    static DARK_STATE: Cell<Option<State<bool>>> = const { Cell::new(None) };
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
