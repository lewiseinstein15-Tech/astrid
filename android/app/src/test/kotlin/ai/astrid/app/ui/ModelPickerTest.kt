package ai.astrid.app.ui

import ai.astrid.app.AstridBridge
import ai.astrid.app.MainActivity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * The model chip opens a picker that SWITCHES the model, it does not just
 * show a label: the rows are the ladder rungs, tapping one moves it to the
 * front of the ladder, and the core reports the new order afterwards.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w412dp-h915dp")
class ModelPickerTest {

    @get:Rule
    val compose = createAndroidComposeRule<MainActivity>()

    private val bridge get() = AstridBridge.bridge

    @Before
    fun nativeLadder() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        AstridBridge.init(context.filesDir)
        runCatching { bridge.configureBackend("native", "", "", "", "") }
        runCatching { bridge.clearProvider() }
        bridge.setLadder(listOf("kilo-auto/free", "pollinations", "offline"))
    }

    /**
     * The bridge is a process-wide singleton: leaving a real network rung in
     * front would make every later class's send stall on the 30 s
     * first-token timeout. Hand it back hermetic.
     */
    @After
    fun restoreHermeticLadder() {
        runCatching { bridge.setLadder(listOf("offline")) }
        runCatching { bridge.configureBackend("native", "", "", "", "") }
    }

    @Test
    fun theChipOpensThePickerWithEveryRung() {
        compose.onNodeWithTag("composer/model").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("picker/rung/kilo-auto/free").assertIsDisplayed()
        compose.onNodeWithTag("picker/rung/pollinations").assertIsDisplayed()
        compose.onNodeWithTag("picker/rung/offline").assertIsDisplayed()
        compose.onNodeWithTag("picker/openhands").assertIsDisplayed()
    }

    @Test
    fun tappingARungMovesItToTheFrontOfTheLadder() {
        compose.onNodeWithTag("composer/model").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("picker/rung/pollinations").performClick()
        compose.waitUntil(5_000) { bridge.ladderRungs().firstOrNull()?.id == "pollinations" }
        // The confirmation lands a frame after the core accepts the switch.
        compose.waitUntil(5_000) {
            compose.onAllNodesWithText("Now serving pollinations").fetchSemanticsNodes().isNotEmpty()
        }
        compose.onNodeWithText("Now serving pollinations").assertIsDisplayed()
    }

    @Test
    fun theRuntimeRowOffersOpenHandsAndNavigatesToItsSetup() {
        compose.onNodeWithTag("composer/model").performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Native agent (this device)").assertIsDisplayed()
        compose.onNodeWithTag("picker/openhands").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("screen/Backend").assertIsDisplayed()
    }
}
