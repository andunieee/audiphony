package dev.podmaster.app

import android.app.NativeActivity
import android.content.res.Configuration
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat

/** The `player*` methods and [leave] are called from Rust. */
class MainActivity : NativeActivity() {
    private external fun nativeSetInsets(
        left: Float,
        top: Float,
        right: Float,
        bottom: Float,
        keyboard: Float,
    )

    private external fun nativeSetDark(dark: Boolean)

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

    override fun onDestroy() {
        super.onDestroy()
        // winit builds one event loop per process: the next launch needs a new one.
        if (!isChangingConfigurations) {
            android.os.Process.killProcess(android.os.Process.myPid())
        }
    }

    fun leave() = runOnUiThread { moveTaskToBack(true) }

    fun playerLoad(
        ticket: Long,
        source: String,
        title: String,
        artist: String,
        cover: String,
        startMs: Long,
        speed: Float,
    ) = runOnUiThread {
        PlaybackService.load(this, Track(ticket, source, title, artist, cover, startMs), speed)
    }

    fun playerPause(paused: Boolean) = runOnUiThread { PlaybackService.pause(paused) }

    fun playerSeek(ms: Long) = runOnUiThread { PlaybackService.seek(ms) }

    fun playerSpeed(speed: Float) = runOnUiThread { PlaybackService.speed(speed) }

    fun playerStop() = runOnUiThread { PlaybackService.stop() }

    fun playerPosition(): Long = PlaybackService.position()

    fun playerDuration(): Long = PlaybackService.duration
}
