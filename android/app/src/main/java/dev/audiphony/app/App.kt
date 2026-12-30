package dev.audiphony.app

import android.app.Application
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.util.Log
import com.yausername.youtubedl_android.YoutubeDL
import java.io.File
import java.util.concurrent.TimeUnit

private const val UPDATED_AT = "ytDlpUpdatedAt"

class App : Application() {
    private external fun nativeInstall()

    override fun onCreate() {
        super.onCreate()
        System.loadLibrary("audiphony")
        nativeInstall()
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
