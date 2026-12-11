package ai.astrid.app.ui

import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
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
import uniffi.astrid_ffi.Bridge

/**
 * Phase 6: the process dies mid-turn (the field report's "OTHER —
 * reclaim_process_start"). The turn cannot finish, so the app must say so
 * once instead of leaving the question unanswered with no explanation.
 */
@RunWith(RobolectricTestRunner::class)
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
        compose.onNodeWithTag("chat/interrupted").assertIsDisplayed()
        compose.onNodeWithTag("chat/interrupted-retry").assertIsDisplayed()
        compose.onNodeWithTag("chat/interrupted-dismiss").performClick()
        compose.onAllNodesWithTag("chat/interrupted").assertCountEquals(0)

        // Consumed: a second launch must not repeat the line.
        assertTrue(Diagnostics.interruptedTurn(context) == null)
        dir.deleteRecursively()
    }
}
