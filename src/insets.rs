//! The Android window is edge-to-edge: `MainActivity` reports what the system bars cover.

/// In logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[cfg(not(target_os = "android"))]
pub fn use_insets() -> Insets {
    Insets::default()
}

#[cfg(target_os = "android")]
mod platform {
    use std::{
        cell::{Cell, RefCell},
        ffi::c_void,
        sync::atomic::{AtomicU32, Ordering},
    };

    use freya::prelude::{
        AccessibilityFocusStrategy, AccessibilityId, Platform, PlatformWindow, State,
        WindowCommand, WritableUtils, use_hook, use_state,
    };
    use freya_winit::integration::is_ime_role;

    use super::Insets;

    static LEFT: AtomicU32 = AtomicU32::new(0);
    static TOP: AtomicU32 = AtomicU32::new(0);
    static RIGHT: AtomicU32 = AtomicU32::new(0);
    static BOTTOM: AtomicU32 = AtomicU32::new(0);
    static KEYBOARD: AtomicU32 = AtomicU32::new(0);

    /// Focusing the root node leaves nothing focused.
    const ROOT: AccessibilityId = AccessibilityId(0);

    thread_local! {
        static STATE: Cell<Option<State<Insets>>> = const { Cell::new(None) };
        static WINDOW: RefCell<Option<PlatformWindow>> = const { RefCell::new(None) };
    }

    pub fn use_insets() -> Insets {
        let state = use_state(Insets::current);
        STATE.with(|cell| cell.set(Some(state)));
        use_hook(|| WINDOW.set(Some(Platform::get().current_window())));
        *state.read()
    }

    /// Freya asks for the keyboard while an input is focused, so once closed it would come back.
    fn release_text_focus() {
        WINDOW.with_borrow(|window| {
            let Some(window) = window else {
                return;
            };
            if is_ime_role(window.focused_accessibility_node.peek().role()) {
                window.send(WindowCommand::FocusAccessibilityNode(
                    AccessibilityFocusStrategy::Node(ROOT),
                ));
            }
        });
    }

    impl Insets {
        fn current() -> Self {
            Self {
                left: f32::from_bits(LEFT.load(Ordering::Relaxed)),
                top: f32::from_bits(TOP.load(Ordering::Relaxed)),
                right: f32::from_bits(RIGHT.load(Ordering::Relaxed)),
                bottom: f32::from_bits(BOTTOM.load(Ordering::Relaxed)),
            }
        }
    }

    fn store(insets: Insets) {
        LEFT.store(insets.left.to_bits(), Ordering::Relaxed);
        TOP.store(insets.top.to_bits(), Ordering::Relaxed);
        RIGHT.store(insets.right.to_bits(), Ordering::Relaxed);
        BOTTOM.store(insets.bottom.to_bits(), Ordering::Relaxed);
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_audiphony_app_MainActivity_nativeSetInsets(
        _env: *mut c_void,
        _this: *mut c_void,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        keyboard: f32,
    ) {
        let insets = Insets {
            left,
            top,
            right,
            bottom,
        };
        let before = f32::from_bits(KEYBOARD.swap(keyboard.to_bits(), Ordering::Relaxed));
        let closed = before > 0. && keyboard == 0.;
        store(insets);

        crate::android::post_to_ui(move |_| {
            if closed {
                release_text_focus();
            }
            STATE.with(|cell| {
                if let Some(mut state) = cell.get() {
                    state.set(insets);
                }
            });
        });
    }
}

#[cfg(target_os = "android")]
pub use platform::use_insets;
