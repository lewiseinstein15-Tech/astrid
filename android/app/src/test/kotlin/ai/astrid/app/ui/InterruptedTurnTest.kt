package ai.astrid.app.ui

import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.core.app.ApplicationProvider
import ai.astrid.app.Diagnostics
import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import uniffi.astrid_ffi.Bridge

/**
 * Phase 6: the process dies mid-turn (the field report's "OTHER —
 * reclaim_process_start"). The turn cannot finish, so the app must say so
 * once instead of leaving the question unanswered with no explanation.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h915dp")
class InterruptedTurnTest {

    @get:Rule
    val compose = createComposeRule()

    private fun tempDir(): File =
        File.createTempFile("astrid-interrupted-", "").let {
            it.delete()
            it.mkdirs()
            it
        }

    @Test
    fun aTurnKilledWithTheProcessIsAnnouncedAndDismissed() {
        val dir = tempDir()
        val bridge = Bridge.withCoreTimeout(
            dbPath = dir.resolve("astrid.db").absolutePath,
            dataDir = dir.resolve("core").absolutePath,
            firstTokenTimeoutSecs = 5uL,
        )
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        Diagnostics.markTurnStart(context, "summarise the build log")

        compose.setContent { ChatScreen(bridge) }
        compose.waitUntil(10_000) {
            compose.onAllNodesWithTag("chat/interrupted").fetchSemanticsNodes().isNotEmpty()
        }
        // #3 grew the welcome hero, so the banner may start below the fold,
        // and the LazyColumn composes its items on demand — settle the
        // layout first (a laid-out banner), then scroll it into view.
        compose.waitUntil(10_000) {
            compose.onAllNodesWithTag("chat/interrupted", useUnmergedTree = true)
                .fetchSemanticsNodes()
                .any { it.boundsInRoot.height > 0 }
        }
        compose.onNodeWithTag("chat/interrupted").performScrollTo()
        compose.waitForIdle()
        // This rule has no Activity host, so the root window is empty and
        // assertIsDisplayed() can never pass (the activity-based suites
        // carry that check). Here the meaningful assertions are: the banner
        // is COMPOSED with real on-screen bounds, and the dismiss flow
        // works.
        compose.waitUntil(10_000) {
            compose.onAllNodesWithTag("chat/interrupted").fetchSemanticsNodes()
                .any { it.boundsInRoot.height > 0 && it.boundsInRoot.top >= 0f }
        }
        compose.onNodeWithTag("chat/interrupted-retry").assertExists()
        compose.onNodeWithTag("chat/interrupted-dismiss").performClick()
        compose.waitForIdle()
        compose.waitUntil(5_000) {
            compose.onAllNodesWithTag("chat/interrupted").fetchSemanticsNodes().isEmpty()
        }

        // Consumed: a second launch must not repeat the line.
        assertTrue(Diagnostics.interruptedTurn(context) == null)
        dir.deleteRecursively()
    }
}
