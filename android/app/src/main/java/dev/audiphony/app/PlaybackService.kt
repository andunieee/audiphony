package dev.audiphony.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.drawable.Icon
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaDescription
import android.media.MediaMetadata
import android.media.MediaPlayer
import android.media.audiofx.LoudnessEnhancer
import android.media.browse.MediaBrowser.MediaItem
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.Process
import android.os.SystemClock
import android.service.media.MediaBrowserService
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import java.io.File
import kotlin.concurrent.thread

private const val TAG = "audiphony"
private const val CHANNEL = "playback"
private const val NOTIFICATION = 1

// What `nativeEvent` in src/player/android.rs reads.
private const val EVENT_LOADED = 0
private const val EVENT_PAUSED = 1
private const val EVENT_RESUMED = 2
private const val EVENT_ENDED = 3
private const val EVENT_FAILED = 4

// What `nativeControl` in src/player/android.rs reads.
private const val CONTROL_TOGGLE = 0
private const val CONTROL_NEXT = 1
private const val CONTROL_STOP = 2
private const val CONTROL_BACK = 3
private const val CONTROL_FORWARD = 4
private const val CONTROL_SEEK_TO = 5

private const val CLOCK_EVERY_MS = 1000L
private const val LOOKUP_MS = 150_000L

private const val ROOT = "root"
private const val QUEUE = "queue"

/** Android Auto and the assistants. Parts of the system are told by their permission. */
private val BROWSERS = setOf(
    "com.google.android.projection.gearhead",
    "com.google.android.googlequicksearchbox",
    "com.google.android.carassistant",
)

class Track(
    val ticket: Long,
    /** Empty while it is being looked up. */
    val source: String,
    val title: String,
    val artist: String,
    val cover: String,
    val startMs: Long,
)

/**
 * Plays with Android's own player as a foreground service, so it goes on with the screen off. Rust decides what
 * plays and what the notification's buttons do. Everything is on the main thread, but [position] and [duration].
 * Cars browse the library through it, even while nothing plays.
 */
class PlaybackService : MediaBrowserService(), AudioManager.OnAudioFocusChangeListener {
    /** Where the player was at a moment, to tell where it is now without asking it. */
    private class Clock(val position: Long, val at: Long, val rate: Float)

    companion object {
        private var running: PlaybackService? = null
        private var starting = false
        private var track: Track? = null
        private var paused = false
        private var speed = 1f
        private var boostDb = 0

        @Volatile
        private var clock: Clock? = null

        @Volatile
        var duration = -1L
            private set

        @JvmStatic
        private external fun nativeEvent(ticket: Long, what: Int, detail: String)

        @JvmStatic
        private external fun nativeControl(what: Int, value: Long)

        @JvmStatic
        private external fun nativeBrowse(dir: String, at: String): String

        @JvmStatic
        private external fun nativePlay(dir: String, item: String, words: String)

        fun load(context: Context, next: Track, nextSpeed: Float, nextBoostDb: Int) {
            track = next
            speed = nextSpeed
            boostDb = nextBoostDb
            paused = false
            clock = null
            duration = -1
            running?.let {
                it.open(next)
                return
            }
            if (starting) return
            val app = context.applicationContext
            try {
                starting = true
                ContextCompat.startForegroundService(app, Intent(app, PlaybackService::class.java))
            } catch (e: IllegalStateException) {
                starting = false
                Log.w(TAG, "cannot start playing", e)
                nativeEvent(next.ticket, EVENT_FAILED, "Android does not let the app start playing now")
            }
        }

        fun pause(newPaused: Boolean) {
            paused = newPaused
            running?.applyPause()
        }

        fun seek(ms: Long) {
            val service = running ?: return
            val player = service.player?.takeIf { service.prepared } ?: return
            player.seekTo(ms, MediaPlayer.SEEK_CLOSEST)
            clock = Clock(ms, SystemClock.elapsedRealtime(), clock?.rate ?: 0f)
            service.show()
        }

        fun speed(newSpeed: Float) {
            speed = newSpeed
            running?.applySpeed()
        }

        fun boost(db: Int) {
            boostDb = db
            running?.applyBoost()
        }

        fun stop() {
            track = null
            running?.finish()
        }

        fun position(): Long {
            val now = clock ?: return -1
            return now.position + ((SystemClock.elapsedRealtime() - now.at) * now.rate).toLong()
        }
    }

    private val main = Handler(Looper.getMainLooper())
    private var player: MediaPlayer? = null
    private var enhancer: LoudnessEnhancer? = null
    private var prepared = false
    private var pausedForFocus = false
    private var noisyRegistered = false
    private var cover: Bitmap? = null
    private lateinit var session: MediaSession
    private lateinit var audio: AudioManager
    private lateinit var focus: AudioFocusRequest
    private val clients = mutableSetOf<String>()
    private var wifiLock: WifiManager.WifiLock? = null

    /** While the address of the track is looked up: no player keeps the phone awake then. */
    private lateinit var lookupLock: PowerManager.WakeLock

    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()

    /** Headphones were unplugged. */
    private val noisy = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = pauseByItself()
    }

    private val tick = object : Runnable {
        override fun run() {
            mark()
            if (prepared && !paused) main.postDelayed(this, CLOCK_EVERY_MS)
        }
    }

    override fun onCreate() {
        super.onCreate()
        val channel = NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW)
        channel.setShowBadge(false)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        audio = getSystemService(AudioManager::class.java)
        focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(attributes)
            .setOnAudioFocusChangeListener(this)
            .setWillPauseWhenDucked(true)
            .build()
        @Suppress("DEPRECATION")
        wifiLock = applicationContext.getSystemService(WifiManager::class.java)
            ?.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "audiphony:playback")
            ?.apply { setReferenceCounted(false) }
        lookupLock = getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "audiphony:lookup")
            .apply { setReferenceCounted(false) }
        session = MediaSession(this, TAG)
        session.setCallback(object : MediaSession.Callback() {
            override fun onPlay() {
                if (track == null) play("", "") else if (paused) nativeControl(CONTROL_TOGGLE, 0)
            }

            override fun onPause() {
                if (!paused) nativeControl(CONTROL_TOGGLE, 0)
            }

            override fun onSkipToNext() = nativeControl(CONTROL_NEXT, 0)

            override fun onStop() = nativeControl(CONTROL_STOP, 0)

            override fun onRewind() = nativeControl(CONTROL_BACK, 0)

            override fun onFastForward() = nativeControl(CONTROL_FORWARD, 0)

            override fun onSeekTo(pos: Long) = nativeControl(CONTROL_SEEK_TO, pos)

            override fun onPlayFromMediaId(mediaId: String, extras: Bundle?) = play(mediaId, "")

            override fun onPlayFromSearch(query: String?, extras: Bundle?) = play("", query.orEmpty())

            override fun onCustomAction(action: String, extras: Bundle?) {
                when (action) {
                    "back" -> nativeControl(CONTROL_BACK, 0)
                    "forward" -> nativeControl(CONTROL_FORWARD, 0)
                }
            }
        })
        session.setPlaybackState(state(PlaybackState.STATE_NONE))
        sessionToken = session.sessionToken
    }

    /** The first use opens the library, which takes a while. */
    private fun play(item: String, words: String) {
        thread { nativePlay(filesDir.path, item, words) }
    }

    override fun onGetRoot(client: String, uid: Int, hints: Bundle?): BrowserRoot? {
        if (hints?.getBoolean(BrowserRoot.EXTRA_RECENT) == true) return null
        val isKnown = uid == Process.myUid() || uid == Process.SYSTEM_UID ||
            (client in BROWSERS && packageManager.getPackagesForUid(uid)?.contains(client) == true) ||
            checkPermission("android.permission.MEDIA_CONTENT_CONTROL", -1, uid) == PackageManager.PERMISSION_GRANTED
        if (!isKnown) return null
        clients += client
        return BrowserRoot(ROOT, null)
    }

    override fun onLoadChildren(parent: String, result: Result<MutableList<MediaItem>>) {
        result.detach()
        val readers = clients.toList()
        thread {
            val lines = nativeBrowse(filesDir.path, parent).lines().filter { it.isNotEmpty() }
            result.sendResult(lines.map { item(it, readers) }.toMutableList())
        }
    }

    private fun item(line: String, readers: List<String>): MediaItem {
        val (plays, id, title, detail, cover) = line.split('\t')
        val description = MediaDescription.Builder().setMediaId(id).setTitle(title).setSubtitle(detail)
        if (cover.isNotEmpty()) {
            val picture = FileProvider.getUriForFile(this, "$packageName.covers", File(cover))
            readers.forEach { grantUriPermission(it, picture, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
            description.setIconUri(picture)
        }
        return MediaItem(description.build(), if (plays == "true") MediaItem.FLAG_PLAYABLE else MediaItem.FLAG_BROWSABLE)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            "toggle" -> nativeControl(CONTROL_TOGGLE, 0)
            "back" -> nativeControl(CONTROL_BACK, 0)
            "forward" -> nativeControl(CONTROL_FORWARD, 0)
            "next" -> nativeControl(CONTROL_NEXT, 0)
            "stop" -> nativeControl(CONTROL_STOP, 0)
        }
        if (running === this) return START_NOT_STICKY
        starting = false
        val next = track
        try {
            val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
            } else {
                0
            }
            ServiceCompat.startForeground(this, NOTIFICATION, notification(), type)
        } catch (e: RuntimeException) {
            Log.w(TAG, "cannot play in the background", e)
            if (next != null) nativeEvent(next.ticket, EVENT_FAILED, "Android does not let the app play now")
            stopSelf()
            return START_NOT_STICKY
        }
        running = this
        if (next == null) finish() else open(next)
        return START_NOT_STICKY
    }

    private fun open(track: Track) {
        release()
        wifiLock?.acquire()
        cover = track.cover.takeIf { it.isNotEmpty() }?.let { BitmapFactory.decodeFile(it) }
        session.isActive = true
        notifyChildrenChanged(QUEUE)
        if (track.source.isEmpty()) {
            lookupLock.acquire(LOOKUP_MS)
            show()
            return
        }
        val new = MediaPlayer()
        player = new
        new.setAudioAttributes(attributes)
        new.setWakeMode(this, PowerManager.PARTIAL_WAKE_LOCK)
        new.setOnPreparedListener {
            if (it !== player) return@setOnPreparedListener
            prepared = true
            duration = it.duration.toLong()
            if (track.startMs > 0) it.seekTo(track.startMs, MediaPlayer.SEEK_CLOSEST)
            clock = Clock(track.startMs, SystemClock.elapsedRealtime(), 0f)
            applyBoost()
            nativeEvent(track.ticket, EVENT_LOADED, "")
            applyPause()
        }
        new.setOnCompletionListener {
            if (it === player && prepared) nativeEvent(track.ticket, EVENT_ENDED, "")
        }
        new.setOnErrorListener { it, what, extra ->
            if (it === player) fail(track, "Android's player cannot play it ($what, $extra)")
            true
        }
        new.setOnSeekCompleteListener {
            if (it !== player) return@setOnSeekCompleteListener
            mark()
            show()
        }
        try {
            if (track.source.startsWith("http")) {
                new.setDataSource(this, Uri.parse(track.source), mapOf("User-Agent" to "Audiphony/0.1"))
            } else if (track.source.startsWith("content://")) {
                new.setDataSource(this, Uri.parse(track.source))
            } else {
                new.setDataSource(track.source)
            }
            new.prepareAsync()
        } catch (e: Exception) {
            Log.w(TAG, "cannot open ${track.source}", e)
            fail(track, "Android's player cannot open it")
            return
        }
        if (!noisyRegistered) {
            registerReceiver(noisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
            noisyRegistered = true
        }
        show()
        if (lookupLock.isHeld) lookupLock.release()
    }

    private fun fail(track: Track, reason: String) {
        release()
        paused = true
        show()
        nativeEvent(track.ticket, EVENT_FAILED, reason)
    }

    private fun applyPause() {
        if (paused && lookupLock.isHeld) lookupLock.release()
        val player = player?.takeIf { prepared } ?: return show()
        if (paused) {
            if (player.isPlaying) player.pause()
        } else if (audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            pausedForFocus = false
            player.start()
            applySpeed()
        } else {
            paused = true
            track?.let { nativeEvent(it.ticket, EVENT_PAUSED, "") }
        }
        mark()
        main.removeCallbacks(tick)
        if (!paused) main.postDelayed(tick, CLOCK_EVERY_MS)
        show()
    }

    /** Only while it plays: a paused player given a speed starts. */
    private fun applySpeed() {
        val player = player?.takeIf { prepared && it.isPlaying } ?: return
        try {
            player.playbackParams = player.playbackParams.setSpeed(speed)
        } catch (e: RuntimeException) {
            Log.w(TAG, "cannot play at $speed", e)
        }
        mark()
        show()
    }

    private fun applyBoost() {
        val player = player?.takeIf { prepared } ?: return
        try {
            if (enhancer == null && boostDb > 0) enhancer = LoudnessEnhancer(player.audioSessionId)
            enhancer?.setTargetGain(boostDb * 100)
            enhancer?.enabled = boostDb > 0
        } catch (e: RuntimeException) {
            Log.w(TAG, "cannot play louder", e)
        }
    }

    private fun pauseByItself() {
        if (paused || player == null) return
        paused = true
        applyPause()
        track?.let { nativeEvent(it.ticket, EVENT_PAUSED, "") }
    }

    override fun onAudioFocusChange(change: Int) {
        when (change) {
            AudioManager.AUDIOFOCUS_LOSS -> {
                pausedForFocus = false
                pauseByItself()
            }
            // Speech cannot be followed at a low volume: pause instead of ducking.
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT, AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
                val wasPlaying = !paused
                pauseByItself()
                pausedForFocus = pausedForFocus || wasPlaying
            }
            AudioManager.AUDIOFOCUS_GAIN -> if (pausedForFocus && paused) {
                pausedForFocus = false
                paused = false
                applyPause()
                if (!paused) track?.let { nativeEvent(it.ticket, EVENT_RESUMED, "") }
            }
        }
    }

    private fun mark() {
        val player = player?.takeIf { prepared } ?: return
        clock = Clock(
            player.currentPosition.toLong(),
            SystemClock.elapsedRealtime(),
            if (player.isPlaying) speed else 0f,
        )
    }

    private fun show() {
        if (running !== this) return
        val track = track ?: return
        val state = when {
            paused -> PlaybackState.STATE_PAUSED
            prepared -> PlaybackState.STATE_PLAYING
            else -> PlaybackState.STATE_BUFFERING
        }
        session.setMetadata(
            MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, track.title)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, track.artist)
                .putLong(MediaMetadata.METADATA_KEY_DURATION, duration)
                .putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, cover)
                .build()
        )
        session.setPlaybackState(state(state))
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION, notification())
    }

    private fun state(state: Int): PlaybackState =
        PlaybackState.Builder()
            .setActions(
                PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE or
                    PlaybackState.ACTION_SKIP_TO_NEXT or PlaybackState.ACTION_STOP or
                    PlaybackState.ACTION_REWIND or PlaybackState.ACTION_FAST_FORWARD or
                    PlaybackState.ACTION_SEEK_TO or PlaybackState.ACTION_PLAY_FROM_MEDIA_ID or
                    PlaybackState.ACTION_PLAY_FROM_SEARCH
            )
            // Cars have no buttons for rewinding and forwarding.
            .addCustomAction("back", "Back", android.R.drawable.ic_media_rew)
            .addCustomAction("forward", "Forward", android.R.drawable.ic_media_ff)
            .setState(state, position().coerceAtLeast(0), if (state == PlaybackState.STATE_PLAYING) speed else 0f)
            .build()

    private fun notification(): Notification {
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).setAction(Intent.ACTION_MAIN)
                .addCategory(Intent.CATEGORY_LAUNCHER),
            PendingIntent.FLAG_IMMUTABLE,
        )
        fun intent(name: String) = PendingIntent.getService(
            this,
            0,
            Intent(this, PlaybackService::class.java).setAction(name),
            PendingIntent.FLAG_IMMUTABLE,
        )
        fun action(name: String, icon: Int, title: String) =
            Notification.Action.Builder(Icon.createWithResource(this, icon), title, intent(name)).build()
        val toggle = if (paused) {
            action("toggle", android.R.drawable.ic_media_play, "Play")
        } else {
            action("toggle", android.R.drawable.ic_media_pause, "Pause")
        }
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setLargeIcon(cover)
            .setContentTitle(track?.title ?: "Audiphony")
            .setContentText(track?.artist)
            .setContentIntent(open)
            .setDeleteIntent(intent("stop"))
            .setCategory(Notification.CATEGORY_TRANSPORT)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOnlyAlertOnce(true)
            .addAction(action("back", android.R.drawable.ic_media_rew, "Back"))
            .addAction(toggle)
            .addAction(action("forward", android.R.drawable.ic_media_ff, "Forward"))
            .addAction(action("next", android.R.drawable.ic_media_next, "Next"))
            .setStyle(
                Notification.MediaStyle()
                    .setMediaSession(session.sessionToken)
                    .setShowActionsInCompactView(0, 1, 2)
            )
            .build()
    }

    private fun release() {
        prepared = false
        main.removeCallbacks(tick)
        enhancer?.release()
        enhancer = null
        player?.release()
        player = null
    }

    private fun letGo() {
        release()
        clock = null
        duration = -1
        audio.abandonAudioFocusRequest(focus)
        wifiLock?.takeIf { it.isHeld }?.release()
        if (lookupLock.isHeld) lookupLock.release()
        if (noisyRegistered) {
            unregisterReceiver(noisy)
            noisyRegistered = false
        }
    }

    private fun finish() {
        running = null
        letGo()
        session.isActive = false
        session.setPlaybackState(state(PlaybackState.STATE_NONE))
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        if (running === this) running = null
        letGo()
        session.release()
        super.onDestroy()
    }
}
