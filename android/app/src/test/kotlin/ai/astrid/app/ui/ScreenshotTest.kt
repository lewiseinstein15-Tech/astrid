package ai.astrid.app.ui

import ai.astrid.app.AstridBridge
import ai.astrid.app.MainActivity
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextReplacement
import androidx.test.core.app.ApplicationProvider
import java.io.File
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Renders the real app on the desktop JVM and writes PNGs to
 * `build/screenshots/` for the README. Not an assertion suite: it drives the
 * screens a reader sees (chat, settings, backend) and captures them.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h915dp-xhdpi")
class ScreenshotTest {

    @get:Rule
    val compose = createAndroidComposeRule<MainActivity>()

    private val out = File("build/screenshots").apply { mkdirs() }
    private val bridge get() = AstridBridge.bridge

    @Before
    fun hermeticLadder() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        AstridBridge.init(context.filesDir)
        bridge.setLadder(listOf("offline"))
    }

    private fun shot(name: String) {
        compose.waitForIdle()
        val view = compose.activity.window.decorView
        check(view.width > 0 && view.height > 0) {
            "decor view not laid out: ${view.width}x${view.height}"
        }
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(bitmap))
        File(out, "$name.png").outputStream().use {
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
        }
    }

    private fun openSettings() {
        compose.onNodeWithTag("header/menu").performClick()
        compose.onNodeWithTag("drawer/Settings").performScrollTo().performClick()
        compose.waitForIdle()
    }

    @Test
    fun chatScreen() {
        compose.waitUntil(20_000) {
            compose.onAllNodesWithTag("chat/input").fetchSemanticsNodes().isNotEmpty()
        }
        compose.onNodeWithTag("chat/input")
            .performTextInput("Review the shell guard and list what it blocks")
        compose.onNodeWithTag("chat/send").performClick()
        compose.waitUntil(30_000) {
            compose.onAllNodesWithTag("msg/assistant").fetchSemanticsNodes().isNotEmpty()
        }
        compose.waitUntil(30_000) {
            compose.onAllNodesWithTag("chat/stop").fetchSemanticsNodes().isEmpty()
        }
        shot("chat")
    }

    @Test
    fun settingsScreen() {
        openSettings()
        shot("settings")
    }

    @Test
    fun backendScreen() {
        openSettings()
        compose.onNodeWithTag("settings/backend").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("backend/url")
            .performTextReplacement("http://192.168.1.20:3000")
        compose.onNodeWithTag("backend/model")
            .performTextReplacement("openhands/claude-sonnet-4-5")
        compose.onNodeWithTag("backend/session-key")
            .performTextInput("sk-demo-session-key")
        shot("backend")
    }
}
