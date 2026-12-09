package ai.astrid.app.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import ai.astrid.app.R
import ai.astrid.app.TurnService
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.astrid_ffi.Bridge

/**
 * Overlays: side menu drawer (02), and the model picker sheet (04) — the
 * honest picker: the built-in kilo-auto/free rung always last, any
 * configured provider row from the bridge, and the plain-language guidance
 * when nothing is configured. Panels consume taps so a tap on a gap never
 * falls through to the scrim.
 */

private val scrimLight = Bg.copy(alpha = 0.45f)
private val scrimMedium = Bg.copy(alpha = 0.55f)

/** Consume taps with no ripple or state change: for panels. */
@Composable
private fun blockClicks(): Modifier = Modifier.clickable(
    interactionSource = remember { MutableInteractionSource() },
    indication = null
) { }

/** One 46dp drawer row with colored dot and a tinted background when active. */
@Composable
private fun DrawerRow(label: String, accent: Color, active: Boolean, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .height(46.dp)
            .background(if (active) tinted(accent) else Color.Transparent)
            .clickable(onClick = onClick)
            .testTag("drawer/$label"),
        verticalAlignment = Alignment.CenterVertically
    ) {
        Box(Modifier.width(3.dp).height(46.dp).background(if (active) accent else Color.Transparent))
        Row(
            Modifier.padding(horizontal = 13.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Dot(accent)
            KitText(label, TextPrimary, 15, FontWeight.SemiBold)
        }
    }
}

/**
 * 02 — side menu: 300dp drawer from the left over a 55% scrim, grouped the
 * way a phone menu should read — section titles first (CHAT, WORK, MEMORY,
 * EXTEND, APP), then the rows that belong to them. One screen per row, no
 * hidden entries.
 */
@Composable
fun SideMenuDrawer(current: Screen, onOpen: (Screen) -> Unit, onClose: () -> Unit) {
    val panelClicks = blockClicks()
    Box(
        Modifier.fillMaxSize().clickable(onClick = onClose).background(scrimMedium),
        contentAlignment = Alignment.CenterStart
    ) {
        Column(
            Modifier
                .width(300.dp)
                .fillMaxSize()
                .background(Surface)
                .border(1.dp, Line)
                .then(panelClicks)
                .statusBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(bottom = 16.dp)
        ) {
            Row(
                Modifier.padding(horizontal = 10.dp, vertical = 6.dp).height(56.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Image(
                    painter = painterResource(R.drawable.logo_mark),
                    contentDescription = null,
                    modifier = Modifier.size(24.dp)
                )
                Spacer(Modifier.width(6.dp))
                KitText("Astrid", TextPrimary, 18, FontWeight.Bold)
                Spacer(Modifier.weight(1f))
                Box(
                    Modifier.size(44.dp).clickable(onClick = onClose),
                    contentAlignment = Alignment.Center
                ) { IconClose() }
            }
            drawerGroups.forEach { group ->
                Box(Modifier.padding(start = 16.dp, top = 14.dp, bottom = 4.dp)) {
                    SectionLabel(group.title, group.accent)
                }
                group.items.forEach { (label, screen) ->
                    DrawerRow(label, screen.accent, screen == current) { onOpen(screen) }
                }
            }
        }
    }
}

/** One titled group of drawer rows. */
data class DrawerGroup(val title: String, val accent: Color, val items: List<Pair<String, Screen>>)

/**
 * Drawer order. Chat first (it is the product), then the work surfaces, the
 * memory surfaces, the extension points, and the app itself last.
 */
val drawerGroups: List<DrawerGroup> = listOf(
    DrawerGroup(
        "CHAT", AccentOrange,
        listOf(
            "Chat" to Screen.Chat,
            "Workspace" to Screen.Workspace,
            "Local models" to Screen.LocalModels,
            "Live trace" to Screen.LiveTrace,
        )
    ),
    DrawerGroup(
        "WORK", AccentCoral,
        listOf("Agents" to Screen.Agents, "Sessions" to Screen.Sessions, "Scheduler" to Screen.Scheduler)
    ),
    DrawerGroup(
        "MEMORY", AccentPurple,
        listOf("Memory" to Screen.Memory, "Skills" to Screen.Skills, "Knowledge" to Screen.Knowledge)
    ),
    DrawerGroup(
        "EXTEND", AccentBlue,
        listOf(
            "Connectors" to Screen.Connectors,
            "Plugins" to Screen.Plugins,
            "MCP Servers" to Screen.McpServers,
        )
    ),
    DrawerGroup(
        "APP", AccentSlate,
        listOf(
            "Settings" to Screen.Settings,
            "Backend" to Screen.Backend,
            "Providers" to Screen.Providers,
            "Approvals" to Screen.ApprovalRules,
            "About" to Screen.About,
        )
    ),
)

/**
 * 04 — the model picker. It is a REAL switch, not a label: the rows are the
 * ladder rungs the core reports (on-device when a model is installed, the
 * keyless kilo-auto/free and pollinations lanes, your own provider, offline),
 * and tapping one moves it to the front of the ladder and rebuilds the core.
 * The OpenHands agent server is a different runtime, so it gets its own row.
 */
@Composable
fun ModelPickerSheet(
    bridge: Bridge,
    onManageProviders: () -> Unit,
    onOpenBackend: () -> Unit = onManageProviders,
    onClose: () -> Unit
) {
    val sheetClicks = blockClicks()
    var rungs by remember {
        mutableStateOf(runCatching { bridge.ladderRungs() }.getOrDefault(emptyList()))
    }
    var backend by remember { mutableStateOf(runCatching { bridge.backendInfo() }.getOrNull()) }
    var note by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()

    fun pick(id: String) {
        if (busy) return
        busy = true
        // Picked rung first, then the rest, offline always last — and never
        // twice: offline is itself a rung in the list.
        val order = (listOf(id) + rungs.map { it.id }.filter { it != id && it != "offline" } + listOf("offline"))
            .distinct()
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching { bridge.setLadder(order) }
            }
            result.onSuccess {
                rungs = it
                note = "Now serving $id"
                runCatching { bridge.appendEvent("ladder.pick", id) }
            }.onFailure { e ->
                note = "Could not switch: ${e.message}"
            }
            busy = false
        }
    }

    fun useOpenHands() {
        if (busy) return
        busy = true
        scope.launch {
            val saved = withContext(Dispatchers.IO) {
                runCatching { bridge.configureBackend("openhands", "", "", "", "") }
            }
            saved.onSuccess {
                backend = it
                note = if (it.kind == "openhands") {
                    "OpenHands is the runtime now"
                } else {
                    "No OpenHands server saved yet — open Settings > Backend"
                }
            }.onFailure { e -> note = "Could not switch: ${e.message}" }
            busy = false
        }
    }

    fun useNative() {
        if (busy) return
        busy = true
        scope.launch {
            val saved = withContext(Dispatchers.IO) {
                runCatching { bridge.configureBackend("native", "", "", "", "") }
            }
            saved.onSuccess {
                backend = it
                note = "Back to the native agent"
            }.onFailure { e -> note = "Could not switch: ${e.message}" }
            busy = false
        }
    }

    val openhands = backend?.kind == "openhands"
    val current = rungs.firstOrNull { it.id != "offline" }?.id
    BoxWithConstraints(Modifier.fillMaxSize().clickable(onClick = onClose).background(scrimMedium)) {
        Column(
            Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                // Cap the sheet: bottom-anchored content taller than the
                // screen would be clipped at the TOP (the title and the
                // switch confirmation live there).
                .heightIn(max = maxHeight * 0.9f)
                .clip(RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp))
                .background(Surface)
                .border(1.dp, Line)
                .then(sheetClicks)
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                KitText("Choose model", TextPrimary, 18, FontWeight.Bold)
                Spacer(Modifier.weight(1f))
                Box(Modifier.size(44.dp).clickable(onClick = onClose), contentAlignment = Alignment.Center) {
                    IconClose()
                }
            }

            note?.let {
                KitText(it, if (it.startsWith("Could not")) Danger else AccentGreen, 12, FontWeight.Medium)
            }

            SectionLabel("AGENT RUNTIME", AccentSlate)
            Box(
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(if (openhands) tinted(AccentGreen) else Surface)
                    .border(1.dp, if (openhands) AccentGreen else Line, RoundedCornerShape(12.dp))
                    .clickable { if (openhands) useNative() else onOpenBackend() }
                    .testTag("picker/openhands")
                    .padding(horizontal = 12.dp, vertical = 10.dp)
            ) {
                Column {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        KitText(
                            if (openhands) "OpenHands agent server" else "Native agent (this device)",
                            TextPrimary, 15, FontWeight.SemiBold
                        )
                        Spacer(Modifier.width(8.dp))
                        Chip(if (openhands) "Active" else "Running", if (openhands) AccentGreen else AccentSlate)
                    }
                    KitText(
                        if (openhands) "Tap to switch back to the native agent"
                        else "Tap to set up an OpenHands server (Settings > Backend)",
                        TextMuted, 12, FontWeight.Medium
                    )
                }
            }

            SectionLabel("MODELS · TRY TOP TO BOTTOM", AccentOrange)
            rungs.forEach { rung ->
                val isCurrent = rung.id == current && !openhands
                Box(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(if (isCurrent) tinted(AccentOrange) else Surface)
                        .border(1.dp, if (isCurrent) AccentOrange else Line, RoundedCornerShape(12.dp))
                        .clickable(enabled = !busy) { pick(rung.id) }
                        .testTag("picker/rung/${rung.id}")
                        .padding(horizontal = 12.dp, vertical = 10.dp)
                ) {
                    Column {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            KitText(rung.id, TextPrimary, 15, FontWeight.SemiBold)
                            Spacer(Modifier.width(8.dp))
                            if (isCurrent) Chip("Current", AccentOrange)
                            else if (rung.builtin && rung.id != "offline") Chip("free", AccentGreen)
                        }
                        KitText(rung.desc, TextMuted, 12, FontWeight.Medium)
                    }
                }
            }

            OutlineButton("Open Settings > Providers", AccentSlate, tag = "provider/manage", onClick = onManageProviders)
        }
    }
}

/**
 * Phase 4 — foreground-service rationale, shown once before the first
 * promotion of a long turn. Same panel idiom as the picker sheet, centered:
 * the copy is TurnService.rationaleText() (the same words the notification
 * uses — nothing the dialog says differs from what the service does).
 * Accept → this and future long turns may promote; Decline → no promotion
 * for this session.
 */
@Composable
fun TurnRationaleDialog(onAccept: () -> Unit, onDecline: () -> Unit) {
    val panelClicks = blockClicks()
    Box(
        Modifier.fillMaxSize().clickable(onClick = onDecline).background(scrimMedium),
        contentAlignment = Alignment.Center
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .padding(24.dp)
                .clip(RoundedCornerShape(20.dp))
                .background(Surface)
                .border(1.dp, Line)
                .then(panelClicks)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                KitText("About notifications", TextPrimary, 18, FontWeight.Bold)
                Spacer(Modifier.weight(1f))
                Box(
                    Modifier.size(44.dp).clickable(onClick = onDecline),
                    contentAlignment = Alignment.Center
                ) { IconClose() }
            }
            KitText(TurnService.rationaleText(), TextMuted, 14, FontWeight.Medium)
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlineButton("Decline", AccentSlate, tag = "rationale/decline", onClick = onDecline)
                OutlineButton("Got it", AccentOrange, tag = "rationale/accept", onClick = onAccept)
            }
        }
    }
}
