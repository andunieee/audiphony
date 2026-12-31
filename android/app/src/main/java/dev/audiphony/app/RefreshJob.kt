package dev.audiphony.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import kotlin.concurrent.thread

const val NEWS_NOTIFICATION = 2
private const val CHANNEL = "news"
private const val JOB = 1
private const val EVERY_MS = 60 * 60 * 1000L

/** Looks for new episodes while the app is closed. */
class RefreshJob : JobService() {
    companion object {
        @JvmStatic
        private external fun nativeRefresh(dir: String): String

        @JvmStatic
        private external fun nativeFinishDownloads()

        fun schedule(context: Context) {
            val scheduler = context.getSystemService(JobScheduler::class.java)
            if (scheduler.getPendingJob(JOB) != null) return
            scheduler.schedule(
                JobInfo.Builder(JOB, ComponentName(context, RefreshJob::class.java))
                    .setPeriodic(EVERY_MS)
                    .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                    .setPersisted(true)
                    .build()
            )
        }
    }

    override fun onStartJob(params: JobParameters): Boolean {
        System.loadLibrary("audiphony")
        thread {
            val news = nativeRefresh(filesDir.path).lines().filter { it.isNotEmpty() }
            if (news.isNotEmpty() && !MainActivity.visible) notify(news)
            nativeFinishDownloads()
            jobFinished(params, false)
        }
        return true
    }

    override fun onStopJob(params: JobParameters) = false

    private fun notify(news: List<String>) {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "New episodes", NotificationManager.IMPORTANCE_LOW)
        )
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).setAction(Intent.ACTION_MAIN)
                .addCategory(Intent.CATEGORY_LAUNCHER),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val title = if (news.size == 1) "New episode" else "${news.size} new episodes"
        val style = Notification.InboxStyle()
        news.take(6).forEach { style.addLine(it) }
        manager.notify(
            NEWS_NOTIFICATION,
            Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(title)
                .setContentText(news.first())
                .setStyle(style)
                .setContentIntent(open)
                .setAutoCancel(true)
                .build(),
        )
    }
}
