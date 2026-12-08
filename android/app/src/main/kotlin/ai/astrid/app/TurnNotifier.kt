package ai.astrid.app

import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat

/**
 * Whether the UI is on screen. A turn that ends while the user is elsewhere
 * must not finish silently — that is the whole point of the notification.
 * Set from the activity's start/stop, which is the cheapest honest signal
 * available without pulling in a lifecycle-process dependency.
 */
object AppVisibility {
    @Volatile
    var visible: Boolean = true
}

/**
 * Phase 3 — when a turn finishes while Astrid is in the background, say so.
 * Tapping the notification reopens the app at the transcript. Nothing is
 * posted while the app is visible: the answer is already on screen.
 */
object TurnNotifier {
    const val CHANNEL_ID = "astrid.turns"
    private const val NOTIFICATION_ID = 4103

    fun ensureChannel(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (manager.getNotificationChannel(CHANNEL_ID) == null) {
            manager.createNotificationChannel(
                android.app.NotificationChannel(
                    CHANNEL_ID,
                    "Astrid turn finished",
                    // LOW: an answer waiting is information, not an alarm.
                    android.app.NotificationManager.IMPORTANCE_LOW,
                )
            )
        }
    }

    fun done(context: Context, preview: String) {
        if (AppVisibility.visible) return
        ensureChannel(context)
        val open = PendingIntent.getActivity(
            context,
            0,
            Intent(context, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val text = preview.replace('\n', ' ').trim()
        val notification = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Astrid finished")
            .setContentText(if (text.length > 100) text.take(100) + "…" else text)
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        context.getSystemService(NotificationManager::class.java)?.notify(NOTIFICATION_ID, notification)
    }

    fun cancel(context: Context) {
        context.getSystemService(NotificationManager::class.java)?.cancel(NOTIFICATION_ID)
    }
}
