//! What the system does for the app: open links, share, read and write files.

use std::path::PathBuf;

use anyhow::Result;

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Opens a link in the browser. Feeds choose their links, so only web ones.
pub fn open_url(url: &str) {
    if is_web(url) {
        platform::open_url(url);
    }
}

pub use platform::{on_wifi, pick_copy, pick_folder, pick_text, save_text, share};

#[cfg(not(target_os = "android"))]
mod platform {
    use freya::clipboard::Clipboard;

    use super::*;
    use crate::engine::Engine;

    /// Desktops do not ask before downloading.
    pub fn on_wifi() -> bool {
        true
    }

    pub fn open_url(url: &str) {
        if let Err(e) = open::that_detached(url) {
            log::error!("could not open {url}: {e}");
        }
    }

    pub fn share(engine: &Engine, _title: &str, url: &str) {
        Clipboard::set_text_deferred(url.to_owned());
        engine.notice("Link copied", false);
    }

    /// None if the user picks no file.
    pub async fn pick_text() -> Option<Result<String>> {
        let file = rfd::AsyncFileDialog::new()
            .set_title("Choose an OPML file")
            .add_filter("OPML", &["opml", "xml"])
            .pick_file()
            .await?;
        Some(Ok(String::from_utf8_lossy(&file.read().await).into_owned()))
    }

    /// The path of a file, and whether it is a copy to delete. None if the user picks none.
    pub async fn pick_copy() -> Option<Result<(PathBuf, bool)>> {
        let file = rfd::AsyncFileDialog::new()
            .set_title("Choose an AntennaPod database")
            .pick_file()
            .await?;
        Some(Ok((file.path().to_owned(), false)))
    }

    /// None if the user picks no folder.
    pub async fn pick_folder() -> Option<Result<String>> {
        let folder = rfd::AsyncFileDialog::new()
            .set_title("Choose a folder of audio files")
            .pick_folder()
            .await?;
        let path = folder.path().to_str().map(str::to_owned);
        Some(path.ok_or_else(|| anyhow::anyhow!("The name of that folder is not valid text")))
    }

    pub async fn save_text(name: &str, text: String) -> Option<Result<()>> {
        let file = rfd::AsyncFileDialog::new()
            .set_file_name(name)
            .save_file()
            .await?;
        Some(file.write(text.as_bytes()).await.map_err(Into::into))
    }
}

#[cfg(target_os = "android")]
mod platform {
    use std::sync::Mutex;

    use anyhow::Context;
    use jni::{EnvUnowned, jni_sig, jni_str, objects::JClass, objects::JString, sys::jboolean};
    use tokio::sync::oneshot;

    use super::*;
    use crate::{android::with_activity, engine::Engine};

    type Answer = Option<std::result::Result<String, String>>;
    static WAITING: Mutex<Option<oneshot::Sender<Answer>>> = Mutex::new(None);

    pub fn on_wifi() -> bool {
        crate::android::on_wifi()
    }

    pub fn open_url(url: &str) {
        with_activity(|env, activity| {
            let url = env.new_string(url)?;
            env.call_method(
                activity,
                jni_str!("openUrl"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[(&url).into()],
            )?;
            Ok(())
        });
    }

    pub fn share(_engine: &Engine, title: &str, url: &str) {
        with_activity(|env, activity| {
            let (title, url) = (env.new_string(title)?, env.new_string(url)?);
            env.call_method(
                activity,
                jni_str!("share"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[(&title).into(), (&url).into()],
            )?;
            Ok(())
        });
    }

    fn wait() -> oneshot::Receiver<Answer> {
        let (tx, rx) = oneshot::channel();
        *WAITING.lock().unwrap() = Some(tx);
        rx
    }

    /// None if the user picks no file.
    pub async fn pick_text() -> Option<Result<String>> {
        let answer = wait();
        crate::android::call_activity(jni_str!("pickFile"));
        Some(answer.await.ok()??.map_err(anyhow::Error::msg))
    }

    /// The path of a file, and whether it is a copy to delete. None if the user picks none.
    pub async fn pick_copy() -> Option<Result<(PathBuf, bool)>> {
        let answer = wait();
        crate::android::call_activity(jni_str!("pickCopy"));
        let path = answer.await.ok()??;
        Some(path.map(|p| (p.into(), true)).map_err(anyhow::Error::msg))
    }

    /// None if the user picks no folder.
    pub async fn pick_folder() -> Option<Result<String>> {
        let answer = wait();
        crate::android::call_activity(jni_str!("pickFolder"));
        Some(answer.await.ok()??.map_err(anyhow::Error::msg))
    }

    pub async fn save_text(name: &str, text: String) -> Option<Result<()>> {
        let answer = wait();
        with_activity(|env, activity| {
            let (name, text) = (env.new_string(name)?, env.new_string(&text)?);
            env.call_method(
                activity,
                jni_str!("saveFile"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[(&name).into(), (&text).into()],
            )?;
            Ok(())
        });
        Some(
            (answer.await.ok()??)
                .map(drop)
                .map_err(anyhow::Error::msg)
                .context("Could not save the file"),
        )
    }

    /// `text` is what was read, or what went wrong; null if the user gave up.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_audiphony_app_MainActivity_nativeFileDone(
        mut unowned_env: EnvUnowned<'_>,
        _class: JClass<'_>,
        ok: jboolean,
        text: JString<'_>,
    ) {
        let outcome = unowned_env.with_env(|env| -> jni::errors::Result<()> {
            let answer = if text.is_null() {
                None
            } else {
                let text = text.try_to_string(env)?;
                Some(if ok as u8 != 0 { Ok(text) } else { Err(text) })
            };
            if let Some(tx) = WAITING.lock().unwrap().take() {
                let _ = tx.send(answer);
            }
            Ok(())
        });
        outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn opens_only_web_links() {
        assert!(super::is_web("https://a.com"));
        assert!(!super::is_web("file:///etc/passwd") && !super::is_web("javascript:x"));
    }
}
