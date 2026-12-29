//! `PlaybackService` plays; this drives it through `MainActivity` and hears back from it.

use std::sync::{Mutex, mpsc};

use jni::{
    EnvUnowned, jni_sig, jni_str,
    objects::{JClass, JString},
    sys::{jint, jlong},
};

use super::{Backend, Command, Track, Update};
use crate::android::with_activity;

static LISTENER: Mutex<Option<mpsc::Sender<Command>>> = Mutex::new(None);

pub fn listen(tx: mpsc::Sender<Command>) {
    *LISTENER.lock().unwrap() = Some(tx);
}

fn tell(command: Command) {
    if let Some(tx) = &*LISTENER.lock().unwrap() {
        let _ = tx.send(command);
    }
}

pub struct Service;

impl Backend for Service {
    /// Without a source `PlaybackService` waits for one.
    fn announce(&self, ticket: u64, track: Track) {
        self.load(ticket, track);
    }

    fn load(&self, ticket: u64, track: Track) {
        let cover = track.cover.unwrap_or_default();
        with_activity(|env, activity| {
            let source = env.new_string(&track.source)?;
            let title = env.new_string(&track.title)?;
            let artist = env.new_string(&track.artist)?;
            let cover = env.new_string(cover.to_string_lossy())?;
            env.call_method(
                activity,
                jni_str!("playerLoad"),
                jni_sig!(
                    "(JLjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;JFI)V"
                ),
                &[
                    (ticket as jlong).into(),
                    (&source).into(),
                    (&title).into(),
                    (&artist).into(),
                    (&cover).into(),
                    (track.start_ms as jlong).into(),
                    (track.speed as f32).into(),
                    jint::from(track.boost_db).into(),
                ],
            )?;
            Ok(())
        });
    }

    fn pause(&self, paused: bool) {
        with_activity(|env, activity| {
            env.call_method(
                activity,
                jni_str!("playerPause"),
                jni_sig!("(Z)V"),
                &[paused.into()],
            )?;
            Ok(())
        });
    }

    fn seek(&self, ms: u64) {
        with_activity(|env, activity| {
            env.call_method(
                activity,
                jni_str!("playerSeek"),
                jni_sig!("(J)V"),
                &[(ms as jlong).into()],
            )?;
            Ok(())
        });
    }

    fn set_speed(&self, speed: f64) {
        with_activity(|env, activity| {
            env.call_method(
                activity,
                jni_str!("playerSpeed"),
                jni_sig!("(F)V"),
                &[(speed as f32).into()],
            )?;
            Ok(())
        });
    }

    fn set_boost(&self, db: u8) {
        with_activity(|env, activity| {
            env.call_method(
                activity,
                jni_str!("playerBoost"),
                jni_sig!("(I)V"),
                &[jint::from(db).into()],
            )?;
            Ok(())
        });
    }

    fn stop(&self) {
        crate::android::call_activity(jni_str!("playerStop"));
    }

    fn position(&self) -> Option<u64> {
        with_activity(|env, activity| {
            env.call_method(activity, jni_str!("playerPosition"), jni_sig!("()J"), &[])?
                .j()
        })
        .and_then(|ms| ms.try_into().ok())
    }

    fn duration(&self) -> Option<u64> {
        with_activity(|env, activity| {
            env.call_method(activity, jni_str!("playerDuration"), jni_sig!("()J"), &[])?
                .j()
        })
        .and_then(|ms| ms.try_into().ok())
    }
}

/// `what` is one of the `EVENT_*` of `PlaybackService`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_podmaster_app_PlaybackService_nativeEvent(
    mut unowned_env: EnvUnowned<'_>,
    _class: JClass<'_>,
    ticket: jlong,
    what: jint,
    detail: JString<'_>,
) {
    let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let update = match what {
            0 => Update::Loaded,
            1 => Update::Paused(true),
            2 => Update::Paused(false),
            3 => Update::Ended,
            _ => Update::Failed(detail.try_to_string(env)?),
        };
        tell(Command::Update(ticket as u64, update));
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// `what` is one of the `CONTROL_*` of `PlaybackService`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_podmaster_app_PlaybackService_nativeControl(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    what: jint,
    value: jlong,
) {
    tell(match what {
        0 => Command::Toggle,
        1 => Command::Next,
        2 => Command::Stop,
        3 => Command::Back,
        4 => Command::Forward,
        _ => Command::SeekTo(value.max(0) as u64),
    });
}
