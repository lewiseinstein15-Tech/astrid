package ai.astrid.app.ui

import ai.astrid.app.MainActivity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * The Providers screen must offer the on-device models on a fresh install —
 * the whole point of the feature is that a new user downloads one and chats
 * with no key and no network.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w412dp-h915dp")
class LocalModelUiTest {

    @get:Rule
    val compose = createAndroidComposeRule<MainActivity>()

    @Test
    fun providersScreenOffersBothTinyModels() {
        compose.onNodeWithTag("header/menu").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("drawer/Settings").performScrollTo().performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("settings/provider").performClick()
        compose.waitForIdle()

        compose.onNodeWithTag("screen/Providers").assertIsDisplayed()
        compose.onNodeWithText("ON-DEVICE MODEL · RUNS HERE · NO NETWORK").assertIsDisplayed()
        compose.onNodeWithText("SmolLM2 360M Instruct").assertIsDisplayed()
        compose.onNodeWithText("Qwen2.5 0.5B Instruct").performScrollTo().assertIsDisplayed()
        // The second card sits below the fold on a phone; it must still exist.
        compose.onNodeWithTag("local/download/smollm2-360m").assertExists()
        compose.onNodeWithTag("local/download/qwen2.5-0.5b").assertExists()
    }
}
