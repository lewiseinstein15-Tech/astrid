package ai.astrid.app.ui

import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * The live bubble is split into sections that read the stream state in their
 * own scope. This renders one real mid-turn state through that structure, so
 * a section that stops being reached (a wrong `derivedStateOf`, a missing
 * branch) fails here instead of in someone's chat.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h915dp-xhdpi")
class LiveTurnRenderTest {

    @get:Rule
    val compose = createComposeRule()

    private fun started(tool: String, args: String) =
        """{"type":"tool_started","receipt":{"tool":"$tool","args_json":${org.json.JSONObject.quote(args)}}}"""

    private fun envelope(vararg events: String) =
        """{"events":[${events.joinToString(",")}],"next":1}"""

    @Test
    fun aLiveTurnShowsPlanNarrationThinkingAndAnswer() {
        val state = TurnStreamState()
        state.reset()
        state.goal = "Find the price"
        foldStreamEnvelope(
            envelope(
                """{"type":"narration_line","text":"searching the web"}""",
                started("web_search", """{"query":"price"}"""),
                """{"type":"reasoning.delta","text":"I should compare two shops."}""",
                """{"type":"answer.delta","text":"The price is **£9**."}""",
            ),
            state,
            0,
        )

        compose.setContent { LiveTurnBubble(state) }

        compose.onNodeWithTag("chat/plan").assertExists()
        compose.onNodeWithTag("chat/tool-card").assertExists()
        compose.onNodeWithTag("chat/thinking-block").assertExists()
        compose.onNodeWithText("searching the web").assertExists()
        compose.onNodeWithText("The price is £9.", substring = true).assertExists()
    }

    @Test
    fun anEmptyTurnRendersOnlyTheThinkingBlock() {
        val state = TurnStreamState()
        state.reset()

        compose.setContent { LiveTurnBubble(state) }

        compose.onNodeWithTag("chat/live-turn").assertExists()
        compose.onNodeWithTag("chat/plan").assertDoesNotExist()
        compose.onNodeWithTag("chat/tool-card").assertDoesNotExist()
    }
}
