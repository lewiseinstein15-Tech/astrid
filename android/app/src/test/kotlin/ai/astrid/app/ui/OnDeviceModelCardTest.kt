package ai.astrid.app.ui

import ai.astrid.app.AstridBridge
import ai.astrid.app.MainActivity
import android.content.Context

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.core.app.ApplicationProvider
import java.io.File
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * "I downloaded the model but I can't use it." The card has to say, in words,
 * which model the agent will ask — and it has to let the user switch between
 * the models on the phone.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w412dp-h915dp")
class OnDeviceModelCardTest {

    @get:Rule
    val compose = createAndroidComposeRule<MainActivity>()

    private val bridge get() = AstridBridge.bridge

    /**
     * The state after a finished download: files on disk, nothing selected.
     *
     * The bridge is a process-wide singleton that earlier test classes may
     * already have created (the compose rule can launch MainActivity before
     * this runs), so never reset it here: write the files where *that* bridge
     * looks and clear whatever selection it inherited.
     */
    @Before
    fun downloadedButNotSelected() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        AstridBridge.init(context.filesDir)
        val bridge = AstridBridge.bridge
        runCatching { bridge.removeLocalModel() }
        val folder = File(bridge.localModelsDir(), "smollm2-360m").apply { mkdirs() }
        File(folder, "smollm2-360m.gguf").writeBytes(ByteArray(4096))
        File(folder, "tokenizer.json").writeText("{}")
    }

    /** Robolectric shares the app data dir, so leave no 4 KB "model" behind. */
    @After
    fun cleanUp() {
        val bridge = AstridBridge.bridge
        runCatching { bridge.removeLocalModel() }
        LocalModelDownloader.delete(bridge.localModelsDir(), "smollm2-360m")
    }

    /** The settings page scrolls; the card sits below the fold on a phone. */
    private fun tap(tag: String) {
        compose.onNodeWithTag(tag).performScrollTo().performClick()
        compose.waitForIdle()
    }

    /**
     * Robolectric keeps the main looper paused, so a coroutine that returns
     * from `Dispatchers.IO` only lands after an idle pass. Alternate idle and
     * a short sleep instead of `waitUntil`, whose condition cannot resume it.
     */
    private fun await(timeoutMs: Long = 20_000, what: String, check: () -> Boolean) {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < deadline) {
            compose.waitForIdle()
            if (check()) return
            Thread.sleep(50)
        }
        throw AssertionError("timed out waiting for: $what")
    }

    private fun openProviders() {
        compose.onNodeWithTag("header/menu").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("drawer/Settings").performScrollTo().performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("settings/provider").performClick()
        compose.waitForIdle()
    }

    @Test
    fun downloadedModelCanBeSelectedAndThenTested() {
        openProviders()
        compose.onNodeWithTag("local/use/smollm2-360m").performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("DOWNLOADED").assertExists()

        tap("local/use/smollm2-360m")
        await(what = "the card says IN USE") {
            compose.onAllNodesWithText("IN USE").fetchSemanticsNodes().isNotEmpty()
        }

        // The card now says what the agent will do, not just "ACTIVE".
        compose.onNodeWithText("IN USE").assertExists()
        compose.onNodeWithText("Selected — the ladder asks this model first.").assertExists()
        assertTrue(
            "the on-device rung is first",
            compose.onAllNodesWithText("on-device", substring = true).fetchSemanticsNodes().isNotEmpty(),
        )

        // A broken download (4 KB of zeros) must surface as a message, not a
        // silent nothing in the chat.
        tap("local/test/smollm2-360m")
        await(60_000, "a visible test failure") {
            compose.onAllNodesWithText("Test failed", substring = true).fetchSemanticsNodes().isNotEmpty()
        }
    }

    @Test
    fun turningOffKeepsTheFilesAndOffersSelectionAgain() {
        bridge.installLocalModel(
            "smollm2-360m",
            File(bridge.localModelsDir(), "smollm2-360m/smollm2-360m.gguf").path,
            File(bridge.localModelsDir(), "smollm2-360m/tokenizer.json").path,
        )
        openProviders()
        compose.onNodeWithTag("local/remove/smollm2-360m").performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("IN USE").assertExists()

        tap("local/remove/smollm2-360m")
        await(what = "the card offers Use again") {
            compose.onAllNodesWithText("IN USE").fetchSemanticsNodes().isEmpty() &&
                compose.onAllNodesWithTag("local/use/smollm2-360m").fetchSemanticsNodes().isNotEmpty()
        }

        compose.onNodeWithTag("local/use/smollm2-360m").performScrollTo().assertIsDisplayed()
        compose.onAllNodesWithTag("local/download/smollm2-360m").fetchSemanticsNodes().let {
            assertTrue("files stay on disk, so no re-download", it.isEmpty())
        }
    }
}
