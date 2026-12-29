package dev.podmaster.app

import android.Manifest
import android.app.NativeActivity
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.widget.Toast
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import kotlin.concurrent.thread

private const val PICK_FILE = 1
private const val SAVE_FILE = 2
private const val PICK_FOLDER = 3
private const val PICK_COPY = 4
private const val MAX_FILE_BYTES = 16 * 1024 * 1024

/** The `player*` methods and [leave] are called from Rust. */
class MainActivity : NativeActivity() {
    companion object {
        @Volatile
        var visible = false
            private set
    }

    private var saving = ""

    private external fun nativeSetInsets(
        left: Float,
        top: Float,
        right: Float,
        bottom: Float,
        keyboard: Float,
    )

    private external fun nativeSetDark(dark: Boolean)

    private external fun nativeForgetNews()

    private external fun nativeFileDone(ok: Boolean, text: String?)

    @Suppress("DEPRECATION")
    override fun onCreate(savedInstanceState: Bundle?) {
        // NativeActivity loads the library with dlopen, which the JVM does not know about.
        System.loadLibrary("podmaster")
        super.onCreate(savedInstanceState)

        WindowCompat.setDecorFitsSystemWindows(window, false)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            window.statusBarColor = Color.TRANSPARENT
            window.navigationBarColor = Color.TRANSPARENT
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isStatusBarContrastEnforced = false
            window.isNavigationBarContrastEnforced = false
        }
        styleBars(resources.configuration)

        ViewCompat.setOnApplyWindowInsetsListener(window.decorView) { _, insets ->
            val density = resources.displayMetrics.density
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
            )
            // The inset can linger once the keyboard is gone.
            val ime = if (insets.isVisible(WindowInsetsCompat.Type.ime())) {
                insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
            } else {
                0
            }
            nativeSetInsets(
                bars.left / density,
                bars.top / density,
                bars.right / density,
                bars.bottom / density,
                ime / density,
            )
            insets
        }

        RefreshJob.schedule(this)

        window.decorView.post {
            findSurface(window.decorView)?.apply {
                isFocusable = true
                isFocusableInTouchMode = true
                requestFocus()
            }
        }
    }

    private fun findSurface(view: View): View? = when (view) {
        is SurfaceView -> view
        is ViewGroup -> (0 until view.childCount).firstNotNullOfOrNull { findSurface(view.getChildAt(it)) }
        else -> null
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        styleBars(newConfig)
    }

    private fun styleBars(config: Configuration) {
        val night = config.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
        nativeSetDark(night)
        WindowCompat.getInsetsController(window, window.decorView).apply {
            isAppearanceLightStatusBars = !night
            isAppearanceLightNavigationBars = !night
        }
    }

    override fun onStart() {
        super.onStart()
        visible = true
        nativeForgetNews()
        getSystemService(NotificationManager::class.java).cancel(NEWS_NOTIFICATION)
    }

    override fun onStop() {
        super.onStop()
        nativeForgetNews()
        visible = false
    }

    override fun onDestroy() {
        super.onDestroy()
        // winit builds one event loop per process: the next launch needs a new one.
        if (!isChangingConfigurations) {
            android.os.Process.killProcess(android.os.Process.myPid())
        }
    }

    fun leave() = runOnUiThread { moveTaskToBack(true) }

    fun openUrl(url: String) = runOnUiThread {
        start(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
    }

    fun share(title: String, url: String) = runOnUiThread {
        val send = Intent(Intent.ACTION_SEND)
            .setType("text/plain")
            .putExtra(Intent.EXTRA_SUBJECT, title)
            .putExtra(Intent.EXTRA_TEXT, "$title\n$url")
        start(Intent.createChooser(send, null))
    }

    private fun start(intent: Intent) {
        try {
            startActivity(intent)
        } catch (e: ActivityNotFoundException) {
            Toast.makeText(this, "No app can open this", Toast.LENGTH_LONG).show()
        }
    }

    fun askToNotify() = runOnUiThread {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val permission = Manifest.permission.POST_NOTIFICATIONS
            if (checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(arrayOf(permission), 0)
            }
        }
    }

    fun pickFile() = runOnUiThread {
        ask(PICK_FILE, Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*"))
    }

    fun pickCopy() = runOnUiThread {
        ask(PICK_COPY, Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*"))
    }

    fun pickFolder() = runOnUiThread {
        ask(PICK_FOLDER, Intent(Intent.ACTION_OPEN_DOCUMENT_TREE))
    }

    fun saveFile(name: String, text: String) = runOnUiThread {
        saving = text
        ask(
            SAVE_FILE,
            Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                .setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE, name),
        )
    }

    @Suppress("DEPRECATION")
    private fun ask(request: Int, intent: Intent) {
        try {
            startActivityForResult(intent, request)
        } catch (e: ActivityNotFoundException) {
            nativeFileDone(false, "This device has no file picker")
        }
    }

    @Deprecated("Deprecated in Java")
    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        val uri = data?.data?.takeIf { resultCode == RESULT_OK } ?: return nativeFileDone(true, null)
        val text = saving
        saving = ""
        // The file can come from the network.
        thread {
            try {
                val answer = when (requestCode) {
                    SAVE_FILE -> write(uri, text)
                    PICK_FOLDER -> keep(uri)
                    PICK_COPY -> copy(uri)
                    else -> read(uri)
                }
                nativeFileDone(true, answer)
            } catch (e: Exception) {
                nativeFileDone(false, e.message ?: "Android could not open the file")
            }
        }
    }

    private fun keep(folder: Uri): String {
        contentResolver.takePersistableUriPermission(folder, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        return folder.toString()
    }

    private fun copy(uri: Uri): String {
        val file = File(cacheDir, "picked")
        contentResolver.openInputStream(uri)!!.use { from -> file.outputStream().use { from.copyTo(it) } }
        return file.path
    }

    private fun write(uri: Uri, text: String): String {
        contentResolver.openOutputStream(uri, "wt")!!.use { it.write(text.toByteArray()) }
        return ""
    }

    private fun read(uri: Uri): String {
        val out = ByteArrayOutputStream()
        contentResolver.openInputStream(uri)!!.use { stream ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val n = stream.read(buffer)
                if (n < 0) break
                out.write(buffer, 0, n)
                if (out.size() > MAX_FILE_BYTES) throw IOException("The file is too large")
            }
        }
        return out.toString("UTF-8")
    }

    fun playerLoad(
        ticket: Long,
        source: String,
        title: String,
        artist: String,
        cover: String,
        startMs: Long,
        speed: Float,
        boostDb: Int,
    ) = runOnUiThread {
        PlaybackService.load(this, Track(ticket, source, title, artist, cover, startMs), speed, boostDb)
    }

    fun playerPause(paused: Boolean) = runOnUiThread { PlaybackService.pause(paused) }

    fun playerSeek(ms: Long) = runOnUiThread { PlaybackService.seek(ms) }

    fun playerSpeed(speed: Float) = runOnUiThread { PlaybackService.speed(speed) }

    fun playerBoost(db: Int) = runOnUiThread { PlaybackService.boost(db) }

    fun playerStop() = runOnUiThread { PlaybackService.stop() }

    fun playerPosition(): Long = PlaybackService.position()

    fun playerDuration(): Long = PlaybackService.duration
}
