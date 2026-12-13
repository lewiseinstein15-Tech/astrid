package ai.astrid.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.astrid_ffi.Bridge

/**
 * Screen registry and app root (Phase 3 fix 3). The drawer items and the
 * provider sheet live here; the attach menu and the SAF/camera flows live in
 * the Chat composer (uploads and photos are message attachments now). Every
 * screen renders REAL data from the bridge — no sample data anywhere. The
 * approval popup is LIVE (phase 5): the core and the app-agent shell surface
 * route their requests through ApprovalHost, in the foreground as a popup and
 * in the background as a notification.
 */
enum class Screen(val title: String, val accent: Color) {
    Chat("Astrid", AccentOrange),
    Workspace("Workspace", AccentOrange),
    LocalModels("Local models", AccentGreen),
    LiveTrace("Live trace", AccentAmber),
    Agents("Agents", AccentCoral),
    Sessions("Sessions", AccentBlue),
    Memory("Memory", AccentPurple),
    Skills("Skills", AccentGreen),
    Knowledge("Knowledge", AccentTeal),
    Connectors("Connectors", AccentPink),
    Plugins("Plugins", AccentYellow),
    McpServers("MCP Servers", AccentIndigo),
    Scheduler("Scheduler", AccentSky),
    Settings("Settings", AccentSlate),
    Backend("Backend", AccentSlate),
    Capabilities("Capabilities", AccentSlate),
    Browser("Browser", AccentSlate),
    Providers("Providers", AccentSlate),
    ApprovalRules("Approvals", AccentSlate),
    About("About", AccentSlate),
}

/**
 * First frame while the core attaches (SQLite open, plugin scan, MCP
 * handshake). The attach runs on Dispatchers.IO in MainActivity; showing a
 * dedicated screen keeps the main thread free instead of freezing on a cold
 * start. An attach failure is shown with a retry, never a blank app.
 */
@Composable
fun AstridBoot(error: String?, onRetry: () -> Unit) {
    Box(
        Modifier.fillMaxSize().background(Bg),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            modifier = Modifier.padding(32.dp),
        ) {
            if (error == null) {
                CircularProgressIndicator(color = AccentOrange)
                Spacer(Modifier.height(20.dp))
                Text("Astrid is waking up…", color = TextPrimary, fontSize = 16.sp)
                Spacer(Modifier.height(6.dp))
                Text("loading the local core", color = TextMuted, fontSize = 13.sp)
            } else {
                Text("Astrid could not start", color = Danger, fontSize = 18.sp)
                Spacer(Modifier.height(10.dp))
                Text(error, color = TextMuted, fontSize = 13.sp)
                Spacer(Modifier.height(20.dp))
                Button(onClick = onRetry) { Text("Try again") }
            }
        }
    }
}

@Composable
fun AstridApp(bridge: Bridge) {
    var screen by remember { mutableStateOf(Screen.Chat) }
    var drawerOpen by remember { mutableStateOf(false) }
    var providerOpen by remember { mutableStateOf(false) }
    // Bumps when a new chat starts or a session is opened; ChatScreen
    // reloads the transcript from the core on change.
    var chatEpoch by remember { mutableIntStateOf(0) }

    // #3: a fresh conversation exists the moment the app opens — no stale
    // transcript from the last run, no extra tap to start chatting. An
    // already-empty active chat is reused (no row pile-up across restarts);
    // a transcripted one is left in the session list and a NEW chat becomes
    // active.
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) {
            runCatching { bridge.ensureFreshChat() }
        }
        chatEpoch++
    }

    fun open(s: Screen) {
        screen = s
        drawerOpen = false
        runCatching { bridge.appendEvent("nav.open", s.title) }
    }

    BackHandler(
        enabled = drawerOpen || providerOpen || screen != Screen.Chat
    ) {
        when {
            providerOpen -> providerOpen = false
            drawerOpen -> drawerOpen = false
            else -> open(Screen.Chat)
        }
    }

    Box(Modifier.fillMaxSize().background(Bg)) {
        when (screen) {
            Screen.Workspace -> WorkspaceScreen(bridge, onMenu = { drawerOpen = true }, onOpen = ::open)
            // Phase 5: the no-key path. A new install can be answering
            // questions without an account, so this is a first-class screen,
            // not a buried setting.
            Screen.LocalModels -> ScreenScaffold("Local models", AccentGreen, { drawerOpen = true }) {
                SectionLabel("RUNS ON THIS PHONE · NO KEY", AccentGreen)
                OnDeviceModelSection(bridge) { }
            }
            Screen.Chat -> ChatScreen(
                bridge = bridge,
                chatEpoch = chatEpoch,
                onMenu = { drawerOpen = true; runCatching { bridge.appendEvent("menu.open", "side menu") } },
                onModelClick = { providerOpen = true; runCatching { bridge.appendEvent("provider.open", "model picker") } },
                onNewChat = {
                    runCatching { bridge.newChat() }
                    chatEpoch++
                    runCatching { bridge.appendEvent("chat.new", "new chat started") }
                },
                onOpenMemory = {
                    open(Screen.Memory)
                    runCatching { bridge.appendEvent("hero.open-memory", "memory") }
                }
            )
            Screen.LiveTrace -> LiveTraceScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Agents -> AgentsScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Sessions -> SessionsScreen(
                bridge,
                onMenu = { drawerOpen = true },
                onOpenSession = { id ->
                    runCatching { bridge.openSession(id) }
                    chatEpoch++
                    open(Screen.Chat)
                }
            )
            Screen.Memory -> MemoryScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Skills -> SkillsScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Knowledge -> KnowledgeScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Connectors -> ConnectorsScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Plugins -> PluginsScreen(bridge, onMenu = { drawerOpen = true })
            Screen.McpServers -> McpServersScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Scheduler -> SchedulerScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Settings -> SettingsScreen(
                bridge = bridge,
                onMenu = { drawerOpen = true },
                onOpen = ::open
            )
            Screen.Backend -> BackendScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Capabilities -> CapabilitiesScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Browser -> BrowserScreen(bridge, onMenu = { drawerOpen = true })
            Screen.Providers -> ProvidersScreen(bridge, onMenu = { drawerOpen = true })
            Screen.ApprovalRules -> ApprovalRulesScreen(bridge, onMenu = { drawerOpen = true })
            Screen.About -> AboutScreen(bridge, onMenu = { drawerOpen = true })
        }

        if (drawerOpen) {
            SideMenuDrawer(current = screen, onOpen = ::open, onClose = { drawerOpen = false })
        }
        if (providerOpen) {
            ModelPickerSheet(
                bridge = bridge,
                onManageProviders = { providerOpen = false; open(Screen.Providers) },
                onOpenBackend = { providerOpen = false; open(Screen.Backend) },
                onClose = { providerOpen = false }
            )
        }
        // Phase 5: the live approval popup — above every screen; the agent
        // waits until Deny or Approve is tapped (or the notification answers).
        ApprovalHost(bridge = bridge)
    }
}
