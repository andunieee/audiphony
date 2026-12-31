package dev.audiphony.app

import android.app.Application
import android.content.ComponentName
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.util.Log
import com.yausername.youtubedl_android.YoutubeDL
import java.io.File
import java.util.concurrent.TimeUnit

/** The launcher entries of the manifest. The orange one has the name the only one once had, for icons to stay. */
private val ICONS = mapOf("Orange" to "MainActivity") +
    listOf("Pink", "Purple", "Blue", "Teal", "Green").associateWith { "${it}Icon" }

private const val UPDATED_AT = "ytDlpUpdatedAt"

/** The `player*` methods are called from Rust, and work without an activity. */
class App : Application() {
    private val main = Handler(Looper.getMainLooper())

    private external fun nativeInstall()

    private external fun nativeNetworkChanged(onWifi: Boolean)

    override fun onCreate() {
        super.onCreate()
        System.loadLibrary("audiphony")
        nativeInstall()
        connectivity.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) =
                nativeNetworkChanged(isWifi(capabilities))

            override fun onLost(network: Network) = nativeNetworkChanged(false)
        })
    }

    private val connectivity get() = getSystemService(ConnectivityManager::class.java)

    private fun isWifi(capabilities: NetworkCapabilities) =
        capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
            capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)

    /** Called from Rust. */
    fun onWifi(): Boolean =
        connectivity.getNetworkCapabilities(connectivity.activeNetwork)?.let(::isWifi) ?: false

    @Volatile
    private var icon: String? = null

    /** Called from Rust. */
    fun setIcon(name: String) {
        icon = name
    }

    /** Not while the app is seen, as that closes it on some phones. */
    fun applyIcon() {
        val wanted = icon.takeIf { it in ICONS } ?: return
        for (name in listOf(wanted) + (ICONS.keys - wanted)) {
            val entry = ComponentName(this, "dev.audiphony.app.${ICONS[name]}")
            val isOn = when (packageManager.getComponentEnabledSetting(entry)) {
                PackageManager.COMPONENT_ENABLED_STATE_DEFAULT -> name == "Orange"
                else -> packageManager.getComponentEnabledSetting(entry) ==
                    PackageManager.COMPONENT_ENABLED_STATE_ENABLED
            }
            if (isOn == (name == wanted)) continue
            val state = if (isOn) {
                PackageManager.COMPONENT_ENABLED_STATE_DISABLED
            } else {
                PackageManager.COMPONENT_ENABLED_STATE_ENABLED
            }
            packageManager.setComponentEnabledSetting(entry, state, PackageManager.DONT_KILL_APP)
        }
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
    ) = onMain {
        PlaybackService.load(this, Track(ticket, source, title, artist, cover, startMs), speed, boostDb)
    }

    fun playerPause(paused: Boolean) = onMain { PlaybackService.pause(paused) }

    fun playerSeek(ms: Long) = onMain { PlaybackService.seek(ms) }

    fun playerSpeed(speed: Float) = onMain { PlaybackService.speed(speed) }

    fun playerBoost(db: Int) = onMain { PlaybackService.boost(db) }

    fun playerStop() = onMain { PlaybackService.stop() }

    fun playerPosition(): Long = PlaybackService.position()

    fun playerDuration(): Long = PlaybackService.duration

    private fun onMain(act: () -> Unit) {
        main.post(act)
    }

    /** Called from Rust, as is [openDocument]. */
    fun listFolder(address: String): String {
        val folder = Uri.parse(address)
        val id = DocumentsContract.getTreeDocumentId(folder)
        val lines = query(DocumentsContract.buildDocumentUriUsingTree(folder, id)).map { it.name } +
            query(DocumentsContract.buildChildDocumentsUriUsingTree(folder, id))
                .filter { it.mime != Document.MIME_TYPE_DIR }
                .map {
                    val file = DocumentsContract.buildDocumentUriUsingTree(folder, it.id)
                    "$file\t${it.modified}\t${it.size}\t${it.name}"
                }
        return lines.joinToString("\n")
    }

    fun openDocument(address: String): Int =
        contentResolver.openFileDescriptor(Uri.parse(address), "r")!!.detachFd()

    private class Entry(val id: String, val name: String, val mime: String?, val modified: Long, val size: Long)

    private fun query(uri: Uri): List<Entry> {
        val columns = arrayOf(
            Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_MIME_TYPE,
            Document.COLUMN_LAST_MODIFIED,
            Document.COLUMN_SIZE,
        )
        return contentResolver.query(uri, columns, null, null, null)!!.use { cursor ->
            buildList {
                while (cursor.moveToNext()) {
                    val name = cursor.getString(1).orEmpty().replace(Regex("[\\r\\n\\t]"), " ")
                    add(Entry(cursor.getString(0), name, cursor.getString(2), cursor.getLong(3), cursor.getLong(4)))
                }
            }
        }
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
        val prefs = getSharedPreferences("audiphony", MODE_PRIVATE)
        val age = System.currentTimeMillis() - prefs.getLong(UPDATED_AT, 0)
        if (age !in 0..TimeUnit.DAYS.toMillis(1)) {
            try {
                tool.updateYoutubeDL(this, YoutubeDL.UpdateChannel._STABLE)
                prefs.edit().putLong(UPDATED_AT, System.currentTimeMillis()).apply()
            } catch (e: Exception) {
                Log.w("audiphony", "yt-dlp stays as it is", e)
            }
        }
        val files = File(noBackupFilesDir, YoutubeDL.baseName)
        return listOf(applicationInfo.nativeLibraryDir, files.path, cacheDir.path).joinToString("\n")
    }
}
