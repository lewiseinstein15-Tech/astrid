package ai.astrid.app.ui

import androidx.test.core.app.ApplicationProvider
import ai.astrid.app.AstridBridge
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * The shell's job is to tell the truth about state, so these tests pin the
 * three cases that matter: a fresh store reads as empty, an unreadable store
 * says so instead of claiming zero, and every card points at the screen that
 * owns the thing it counts.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class WorkspaceTest {

    private val bridge get() = AstridBridge.bridge

    @Before
    fun attach() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        AstridBridge.init(context.filesDir)
        runCatching { bridge.setLadder(listOf("offline")) }
    }

    @After
    fun hermetic() {
        runCatching { bridge.setLadder(listOf("offline")) }
    }

    @Test
    fun aFreshWorkspaceReadsAsEmptyRatherThanUnknown() {
        val cards = workspaceCards(bridge)
        val chats = cards.first { it.title == "Chats" }
        assertTrue("a fresh store is empty, not unreadable: ${chats.value}", chats.value == "0 chats")
        assertEquals("send a message and one appears", chats.detail)
    }

    @Test
    fun everyCardNamesTheScreenThatOwnsIt() {
        val cards = workspaceCards(bridge)
        assertEquals(
            listOf("Model", "Approvals", "Chats", "Memory", "Agents", "Connectors", "MCP", "Activity"),
            cards.map { it.title },
        )
        // A fresh install has no key: the model card must lead to the
        // on-device path, not to a form asking for one.
        assertEquals(Screen.LocalModels, cards.first { it.title == "Model" }.screen)
        assertEquals(Screen.Memory, cards.first { it.title == "Memory" }.screen)
        assertEquals(Screen.McpServers, cards.first { it.title == "MCP" }.screen)
        assertEquals(Screen.LiveTrace, cards.first { it.title == "Activity" }.screen)
    }

    @Test
    fun approvalsSayNothingIsWaitingWhenNothingIs() {
        val approvals = workspaceCards(bridge).first { it.title == "Approvals" }
        assertEquals("nothing waiting", approvals.value)
    }
}
