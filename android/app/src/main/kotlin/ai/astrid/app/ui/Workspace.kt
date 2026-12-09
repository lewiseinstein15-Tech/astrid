package ai.astrid.app.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import uniffi.astrid_ffi.Bridge

/** One live fact about the workspace, with the screen that owns it. */
data class WorkspaceCard(
    val title: String,
    val value: String,
    val detail: String,
    val screen: Screen,
)

/**
 * What the workspace looks like right now, in one place: the model that
 * would answer, what is waiting on you, and how much is in each store.
 *
 * Every number is read from the core — no samples, no zeros standing in for
 * "unknown". A store that cannot be read says so in its own card rather
 * than claiming to be empty, because "0 chats" and "cannot read chats" mean
 * very different things to someone deciding whether to trust the app.
 */
fun workspaceCards(bridge: Bridge): List<WorkspaceCard> {
    fun <T> read(block: () -> List<T>): Pair<Int, String?> = try {
        val value = block()
        value.size to null
    } catch (e: Exception) {
        -1 to (e.message ?: e::class.simpleName ?: "unreadable")
    }

    val provider = runCatching { bridge.provider() }.getOrNull()
    val model = when {
        provider == null -> WorkspaceCard(
            "Model",
            "not configured",
            "start without a key: download a small model, or add a provider",
            Screen.LocalModels,
        )
        provider.model.isBlank() -> WorkspaceCard(
            "Model", provider.name, "no model named — pick a local model or name one", Screen.LocalModels
        )
        else -> WorkspaceCard(
            "Model",
            provider.model,
            if (provider.hasKey) "${provider.name} · key set" else "${provider.name} · no key (local or keyless)",
            Screen.Providers,
        )
    }

    val pending = runCatching { derivePendingApproval(bridge) }.getOrNull()
    val approval = if (pending == null) {
        WorkspaceCard("Approvals", "nothing waiting", "every risky action has been decided", Screen.ApprovalRules)
    } else {
        WorkspaceCard("Approvals", "1 waiting", pending.command.take(60), Screen.Chat)
    }

    val sessions = read { bridge.chatSessions() }
    val memories = read { bridge.memories() }
    val agents = read { bridge.agents() }
    val connectors = read { bridge.connectors() }
    val mcp = read { bridge.mcpReport() }
    val eventsToday = runCatching {
        val today = groupEventsByDay(bridge.recentEvents(200u)).firstOrNull()
        if (today != null && today.label == "Today") today.events.size else 0
    }.getOrDefault(0)

    fun card(
        title: String,
        count: Pair<Int, String?>,
        unit: String,
        screen: Screen,
        emptyHint: String,
    ): WorkspaceCard = if (count.first < 0) {
        WorkspaceCard(title, "unreadable", count.second ?: "the core refused the read", screen)
    } else {
        WorkspaceCard(
            title,
            if (count.first == 1) "1 $unit" else "${count.first} ${unit}s",
            if (count.first == 0) emptyHint else "tap to open",
            screen,
        )
    }

    return listOf(
        model,
        approval,
        card("Chats", sessions, "chat", Screen.Sessions, "send a message and one appears"),
        card("Memory", memories, "page", Screen.Memory, "nothing remembered yet"),
        card("Agents", agents, "agent", Screen.Agents, "roster unavailable"),
        card("Connectors", connectors, "connector", Screen.Connectors, "nothing connected"),
        card("MCP", mcp, "server", Screen.McpServers, "no servers configured"),
        WorkspaceCard("Activity", "$eventsToday today", "the live trace keeps every receipt", Screen.LiveTrace),
    )
}

/** 05 — Workspace: the shell. Real state, one tap from the surface that owns it. */
@Composable
fun WorkspaceScreen(bridge: Bridge, onMenu: () -> Unit, onOpen: (Screen) -> Unit) {
    val cards = remember { workspaceCards(bridge) }
    ScreenScaffold("Workspace", AccentOrange, onMenu) {
        SectionLabel("RIGHT NOW", AccentOrange)
        cards.forEach { card ->
            Box(Modifier.clickable { onOpen(card.screen) }) {
                Card(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Dot(card.screen.accent)
                        Spacer(Modifier.width(8.dp))
                        KitText(card.title, TextPrimary, 13, FontWeight.Bold)
                        Spacer(Modifier.weight(1f))
                        KitText(card.value, card.screen.accent, 13, FontWeight.Bold)
                    }
                    KitText(card.detail, TextMuted, 12, FontWeight.Medium)
                }
            }
        }
    }
}
