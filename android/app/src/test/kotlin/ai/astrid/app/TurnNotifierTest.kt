package ai.astrid.app

import android.app.NotificationManager
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * Phase 3 — a turn that ends while the user is elsewhere must not finish
 * silently. Nothing is posted while the app is on screen; the answer is
 * already there.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class TurnNotifierTest {

    private val context get() = ApplicationProvider.getApplicationContext<Context>()
    private val manager get() = context.getSystemService(NotificationManager::class.java)

    @Before
    fun clear() {
        TurnNotifier.cancel(context)
    }

    @After
    fun restoreVisibility() {
        AppVisibility.visible = true
    }

    @Test
    fun nothingIsPostedWhileTheAppIsOnScreen() {
        AppVisibility.visible = true
        TurnNotifier.done(context, "the answer you can already see")
        assertTrue(shadowOf(manager).allNotifications.isEmpty())
    }

    @Test
    fun aTurnThatEndsInTheBackgroundSaysSo() {
        AppVisibility.visible = false
        TurnNotifier.done(context, "the release is published")
        val posted = shadowOf(manager).allNotifications
        assertEquals(1, posted.size)
        val n = posted.first()
        assertEquals("Astrid finished", n.extras.getCharSequence("android.title").toString())
        assertTrue(n.extras.getCharSequence("android.text").toString().contains("the release is published"))
        // LOW importance: an answer waiting is information, not an alarm.
        val channel = manager.getNotificationChannel(TurnNotifier.CHANNEL_ID)
        assertEquals(NotificationManager.IMPORTANCE_LOW, channel.importance)
        TurnNotifier.cancel(context)
        assertTrue(shadowOf(manager).allNotifications.isEmpty())
    }

    @Test
    fun aLongAnswerIsTruncatedAndOneLine() {
        AppVisibility.visible = false
        val long = "line one\n" + "x".repeat(200)
        TurnNotifier.done(context, long)
        val text = shadowOf(manager).allNotifications.first()
            .extras.getCharSequence("android.text").toString()
        assertTrue("got: $text", !text.contains('\n'))
        assertTrue("got: $text", text.endsWith("…"))
        assertTrue("got: $text", text.length <= 101)
    }
}
