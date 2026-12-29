package dev.podmaster.app

import android.app.Application
import android.util.Log
import com.yausername.youtubedl_android.YoutubeDL
import java.io.File
import java.util.concurrent.TimeUnit

private const val UPDATED_AT = "ytDlpUpdatedAt"

class App : Application() {
    private external fun nativeInstall()

    override fun onCreate() {
        super.onCreate()
        System.loadLibrary("podmaster")
        nativeInstall()
    }

    /**
     * Called from Rust. Unpacks yt-dlp and updates it daily, as YouTube breaks the older ones. Gives where the
     * programs, their files and the cache are.
     */
    @Synchronized
    fun prepareYtDlp(): String {
        // Threads made by Rust have none, and the updater needs it.
        Thread.currentThread().contextClassLoader = classLoader
        val tool = YoutubeDL.getInstance()
        tool.init(this)
        val prefs = getSharedPreferences("podmaster", MODE_PRIVATE)
        val age = System.currentTimeMillis() - prefs.getLong(UPDATED_AT, 0)
        if (age !in 0..TimeUnit.DAYS.toMillis(1)) {
            try {
                tool.updateYoutubeDL(this, YoutubeDL.UpdateChannel._STABLE)
                prefs.edit().putLong(UPDATED_AT, System.currentTimeMillis()).apply()
            } catch (e: Exception) {
                Log.w("podmaster", "yt-dlp stays as it is", e)
            }
        }
        val files = File(noBackupFilesDir, YoutubeDL.baseName)
        return listOf(applicationInfo.nativeLibraryDir, files.path, cacheDir.path).joinToString("\n")
    }
}
