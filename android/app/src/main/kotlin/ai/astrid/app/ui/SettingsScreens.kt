package ai.astrid.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import android.content.pm.PackageManager
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ai.astrid.app.Updater
import ai.astrid.app.UpdateState
import uniffi.astrid_ffi.Bridge
import uniffi.astrid_ffi.LadderRungRecord
import uniffi.astrid_ffi.NetSelfTestCheck
import uniffi.astrid_ffi.NetSelfTestReport

/**
 * The settings cluster. Settings reads the live version and permissions
 * profile from the core; Providers (was Custom provider) persists the rung
 * and the ladder is rebuilt; Approval rules are stored CRUD (enforcement
 * lands in phase 9); About shows only what is true — no fake update rows.
 */

/** 16 — Settings: GENERAL (approvals, about, profile) + PROVIDERS groups. */
@Composable
fun SettingsScreen(bridge: Bridge, onMenu: () -> Unit, onOpen: (Screen) -> Unit) {
    val version = remember { bridge.appInfo().version }
    val profile = remember { runCatching { bridge.permissionsProfile() }.getOrDefault("unknown") }
    val provider = remember { runCatching { bridge.provider() }.getOrNull() }
    val backend = remember { runCatching { bridge.backendInfo() }.getOrNull() }

    ScreenScaffold("Settings", AccentSlate, onMenu) {
        SectionLabel("AGENT RUNTIME", AccentSlate)
        val openhands = backend?.kind == "openhands"
        ListRow(
            letter = if (openhands) "O" else "N",
            accent = AccentSlate,
            title = if (openhands) "OpenHands agent server" else "Native agent",
            subtitle = if (openhands) {
                "${backend.baseUrl} · ${backend.model}"
            } else {
                "built-in ladder, tools, skills and plugins"
            },
            chipLabel = backend?.kind ?: "unknown",
            tag = "settings/backend",
            onClick = { onOpen(Screen.Backend) }
        )
        SectionLabel("GENERAL", AccentSlate)
        ListRow("A", AccentSlate, "Approvals", "Live — risky commands ask first (phase 5)", tag = "settings/approvals") {
            onOpen(Screen.ApprovalRules)
        }
        ListRow("C", AccentSlate, "Capabilities", "The registry the app ships — built, partial, absent", tag = "settings/capabilities") {
            onOpen(Screen.Capabilities)
        }
        val browserOn = remember { runCatching { bridge.browserToolsEnabled() }.getOrDefault(false) }
        ListRow(
            "B", AccentSlate, "Browser tools",
            "Open, read and click real pages in a private WebView",
            chipLabel = if (browserOn) "On" else "Off",
            chipAccent = if (browserOn) AccentGreen else TextMuted,
            tag = "settings/browser",
        ) { onOpen(Screen.Browser) }
        ListRow("A", AccentSlate, "About and updates", "Version and build info", chipLabel = "v$version", tag = "settings/about") {
            onOpen(Screen.About)
        }
        ListRow(
            "P", AccentSlate, "Permission profile",
            "Safe tools run; risky calls are denied headlessly",
            chipLabel = profile
        )
        SectionLabel("PROVIDERS", AccentSlate)
        val configured = provider != null && provider.baseUrl.isNotEmpty()
        ListRow(
            letter = if (configured) (provider?.name?.firstOrNull()?.uppercase() ?: "P") else "O",
            accent = AccentSlate,
            title = if (configured) provider!!.name else "built-in free rungs",
            subtitle = if (configured) {
                "${provider!!.baseUrl} · ${provider!!.model.ifEmpty { "default model" }}"
            } else {
                // Honest: four keyless built-ins answer first, offline last —
                // the real order lives in Settings > Providers.
                "Kilo, Pollinations, LLM7 and OVHcloud answer first; offline last"
            },
            chipLabel = if (configured) "Configured" else "4 built-in",
            tag = "settings/provider",
            onClick = { onOpen(Screen.Providers) }
        )
        FilledButton("Add custom provider", AccentSlate, tag = "settings/add-provider") {
            onOpen(Screen.Providers)
        }
    }
}

/**
 * Browser tools — the opt-in gate for the five `browser_*` tools.
 *
 * Attaching the host at boot only stores a context; the WebView does not exist
 * until a call needs it. This screen is where the engine is asked to prove
 * itself on THIS device (the P0 check: create the WebView, open the devtools
 * socket, answer a CDP command). Only a probe that answers turns the group on.
 * A device where the WebView misbehaves keeps chat on the 28 builtins.
 */
@Composable
fun BrowserScreen(bridge: Bridge, onMenu: () -> Unit) {
    val runtime = ai.astrid.app.browser.BrowserRuntime
    var enabled by remember { mutableStateOf(runCatching { bridge.browserToolsEnabled() }.getOrDefault(false)) }
    var tools by remember { mutableStateOf(runCatching { bridge.toolNames().size }.getOrDefault(0)) }
    var probe by remember { mutableStateOf<String?>(null) }
    var probed by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    ScreenScaffold("Browser", AccentSlate, onMenu) {
        Card(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            KitText(
                if (enabled) "Browser tools are on" else "Browser tools are off",
                if (enabled) AccentGreen else TextMuted, 15, FontWeight.Bold
            )
            KitText(
                "$tools tools in the model's list" + if (enabled) " (browser group included)" else " (browser group excluded)",
                TextMuted, 12, FontWeight.Medium
            )
            KitText(
                if (bridge.browserAttached()) "Engine attached" else "No engine attached",
                TextMuted, 12, FontWeight.Medium
            )
            val why = runtime.lastError
            if (why.isNotEmpty()) KitText(why, Danger, 12, FontWeight.Medium)
        }
        SectionLabel("DEVICE CHECK", AccentSlate)
        Card(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            KitText(
                "Creates the WebView, opens the devtools socket and asks it one question. " +
                    "If this fails, the tools would fail on every call, so they stay off.",
                TextMuted, 12, FontWeight.Medium
            )
            val answer = probe
            if (answer != null) KitText(answer, if (probed) AccentGreen else Danger, 12, FontWeight.Medium)
            val failure = error
            if (failure != null) KitText(failure, Danger, 12, FontWeight.Medium)
            OutlineButton(
                if (busy) "Checking…" else "Check this device",
                AccentSlate,
                tag = "browser/probe"
            ) {
                if (busy) return@OutlineButton
                busy = true
                error = null
                scope.launch {
                    val result = withContext(Dispatchers.IO) {
                        runCatching { bridge.browserProbe() }
                    }
                    result.onSuccess { caps ->
                        probed = caps.cdp
                        probe = if (caps.cdp) {
                            "CDP answered · WebView ${caps.webviewVersion.ifEmpty { "unknown" }} · " +
                                "${caps.domains.size} domains"
                        } else {
                            caps.notes.firstOrNull() ?: "the devtools endpoint did not answer"
                        }
                    }.onFailure {
                        probed = false
                        probe = null
                        error = it.message ?: it::class.simpleName ?: "the probe failed"
                    }
                    busy = false
                }
            }
            FilledButton(
                if (enabled) "Turn browser tools off" else "Turn browser tools on",
                if (enabled) Danger else AccentGreen,
                tag = "browser/toggle"
            ) {
                if (busy) return@FilledButton
                if (!enabled && !probed) {
                    error = "Run the device check first: an engine that cannot answer would fail every call."
                    return@FilledButton
                }
                busy = true
                error = null
                scope.launch {
                    val wanted = !enabled
                    val saved = withContext(Dispatchers.IO) {
                        runCatching { bridge.setBrowserToolsEnabled(wanted) }
                    }
                    saved.onSuccess {
                        enabled = wanted
                        tools = runCatching { bridge.toolNames().size }.getOrDefault(tools)
                    }.onFailure {
                        error = it.message ?: it::class.simpleName ?: "the change did not apply"
                    }
                    busy = false
                }
            }
        }
    }
}

/** 16b — Backend: switch between the native agent and an OpenHands agent
 * server. Keys are written to app-private files (0600) and the core is
 * rebuilt, so the choice applies without a relaunch. */
@Composable
fun BackendScreen(bridge: Bridge, onMenu: () -> Unit) {
    var info by remember { mutableStateOf(runCatching { bridge.backendInfo() }.getOrNull()) }
    var baseUrl by remember { mutableStateOf(info?.baseUrl.orEmpty()) }
    var model by remember { mutableStateOf(info?.model.orEmpty()) }
    var sessionKey by remember { mutableStateOf("") }
    var llmKey by remember { mutableStateOf("") }
    var result by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()

    fun save(target: String) {
        if (busy) return
        scope.launch {
            busy = true
            result = null
            val saved = withContext(Dispatchers.IO) {
                runCatching {
                    bridge.configureBackend(
                        kind = target,
                        baseUrl = baseUrl.trim(),
                        model = model.trim(),
                        sessionKey = sessionKey,
                        llmKey = llmKey,
                    )
                }
            }
            saved.onSuccess {
                info = it
                baseUrl = it.baseUrl
                model = it.model
                sessionKey = ""
                llmKey = ""
                result = if (it.kind == "openhands") {
                    "Saved — the core restarted on OpenHands at ${it.baseUrl}."
                } else {
                    "Saved — the core restarted on the native agent."
                }
                runCatching { bridge.appendEvent("backend.saved", it.kind) }
            }.onFailure { e ->
                result = "Save failed: ${e.message}"
                // The switch was refused, so the runtime did not change:
                // re-read it instead of leaving the card on a stale value.
                info = runCatching { bridge.backendInfo() }.getOrNull()
            }
            busy = false
        }
    }

    ScreenScaffold("Backend", AccentSlate, onMenu) {
        SectionLabel("CURRENT RUNTIME", AccentSlate)
        info?.let { current ->
            Card {
                KitText(
                    if (current.kind == "openhands") "OpenHands agent server" else "Native agent",
                    TextPrimary, 14, FontWeight.Bold
                )
                if (current.kind == "openhands") {
                    KitText("${current.baseUrl} · ${current.model}", TextMuted, 12, FontWeight.Medium)
                    KitText(
                        "session key: ${if (current.hasSessionKey) "stored" else "not set (server auth off)"} · " +
                            "LLM key: ${if (current.hasLlmKey) "stored" else "not set"}",
                        TextMuted,
                        12,
                        FontWeight.Medium
                    )
                }
            }
        }

        SectionLabel("OPENHANDS AGENT SERVER", AccentSlate)
        FormField("Base URL (the server's LAN address)", baseUrl, tag = "backend/url") { baseUrl = it }
        FormField(
            "Model ID (empty uses the app's provider)",
            model,
            tag = "backend/model",
            placeholder = "empty = the provider model"
        ) { model = it }
        FormField("Session key (only if the server sets OH_SESSION_API_KEYS_0)", sessionKey, tag = "backend/session-key", secret = true) { sessionKey = it }
        FormField(
            "LLM API key (empty uses the provider's key)",
            llmKey,
            tag = "backend/llm-key",
            secret = true
        ) { llmKey = it }
        OutlineButton("Check reachability", AccentSlate, tag = "backend/probe") {
            if (busy) return@OutlineButton
            scope.launch {
                busy = true
                val p = withContext(Dispatchers.IO) {
                    runCatching { bridge.probeBackend(baseUrl.trim()) }.getOrNull()
                }
                result = when {
                    p == null -> "Could not run the check."
                    p.reachable -> "Reachable — ${p.detail} in ${p.ms} ms."
                    else -> "Not reachable — ${p.detail}. Turns would fail; the switch will be refused."
                }
                busy = false
            }
        }
        FilledButton(
            if (busy) "Restarting the core…" else "Use OpenHands",
            AccentOrange,
            tag = "backend/openhands"
        ) { save("openhands") }
        result?.let {
            Card {
                KitText(
                    it,
                    if (it.startsWith("Save failed")) Danger else AccentGreen,
                    13,
                    FontWeight.Bold
                )
            }
        }
        FilledButton("Use the native agent", AccentSlate, tag = "backend/native") { save("native") }

        Card {
            KitText(
                "The server must be reachable from the phone (same Wi-Fi or a tunnel). " +
                    "Model and LLM key default to the provider in Settings > Providers. " +
                    "A session key is only needed when the server sets OH_SESSION_API_KEYS_0. " +
                    "Keys are stored in app-private files with mode 0600 — never in config.toml, " +
                    "never in the environment.",
                TextMuted,
                12,
                FontWeight.Medium
            )
        }
    }
}

/** 17 — Providers: the form persists into the ladder (real rebuild). The
 * ladder order is editable and every rung carries the network self-test
 * (INTERNET permission, DNS, HTTPS handshake, a real chat request) with a
 * Copy report button — raw errors, never swallowed. */
@Composable
fun ProvidersScreen(bridge: Bridge, onMenu: () -> Unit) {
    val saved = remember { runCatching { bridge.provider() }.getOrNull() }
    var name by remember { mutableStateOf(saved?.name ?: "") }
    var baseUrl by remember { mutableStateOf(saved?.baseUrl ?: "") }
    var apiKey by remember { mutableStateOf("") }
    var modelId by remember { mutableStateOf(saved?.model ?: "") }
    var result by remember { mutableStateOf<String?>(null) }

    // Ladder order + network self-test state.
    var rungs by remember {
        mutableStateOf(runCatching { bridge.ladderRungs() }.getOrDefault(emptyList()))
    }
    var reports by remember { mutableStateOf(mapOf<String, NetSelfTestReport>()) }
    // Build 2 (decisions A.20): per-rung rolling health — failures, cooldown
    // and last error, rendered under each rung so a cooling rung says WHY it
    // would be skipped.
    var rungHealth by remember {
        mutableStateOf(runCatching { bridge.rungHealth().associate { it.id to it } }.getOrDefault(emptyMap()))
    }
    var testing by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboardManager.current
    val context = LocalContext.current
    val hasInternet = remember {
        ContextCompat.checkSelfPermission(context, "android.permission.INTERNET") ==
            PackageManager.PERMISSION_GRANTED
    }

    fun testRung(id: String) {
        if (testing != null) return
        scope.launch {
            testing = id
            reports = reports + (id to runCatching {
                withContext(Dispatchers.IO) { bridge.netSelftest(id) }
            }.getOrElse { e ->
                NetSelfTestReport(
                    id,
                    listOf(NetSelfTestCheck("error", false, "${e::class.simpleName}: ${e.message}", 0uL))
                )
            })
            // A self-test attempt also moves the rung's rolling health.
            rungHealth = runCatching { bridge.rungHealth().associate { it.id to it } }.getOrDefault(rungHealth)
            testing = null
        }
    }

    fun moveRung(id: String, delta: Int) {
        val ordered = rungs.filter { it.id != "offline" }
        val idx = ordered.indexOfFirst { it.id == id }
        if (idx == -1) return
        val newIdx = idx + delta
        if (newIdx < 0 || newIdx >= ordered.size) return
        val mutable = ordered.toMutableList()
        val item = mutable.removeAt(idx)
        mutable.add(newIdx, item)
        runCatching { bridge.setLadder(mutable.map { it.id }) }
            .onSuccess { rungs = it }
            .onFailure { e -> result = "Reorder failed: ${e.message}" }
    }

    fun reportText(): String = buildString {
        appendLine(
            "Astrid network self-test — v${ai.astrid.app.BuildConfig.VERSION_NAME} " +
                "(code ${ai.astrid.app.BuildConfig.VERSION_CODE})"
        )
        appendLine("INTERNET permission: ${if (hasInternet) "granted" else "DENIED"}")
        rungs.forEach { rung ->
            appendLine("— rung ${rung.id} —")
            val rep = reports[rung.id]
            if (rep == null) appendLine("(not tested)") else rep.checks.forEach { c ->
                appendLine("${c.name}: ${if (c.ok) "ok" else "ERROR"} in ${c.ms} ms — ${c.detail}")
            }
        }
    }

    ScreenScaffold("Providers", AccentSlate, onMenu) {
        SectionLabel("YOUR OWN OPENAI-COMPATIBLE RUNG", AccentSlate)
        FormField("Provider name", name, tag = "provider/name") { name = it }
        FormField("Base URL", baseUrl, tag = "provider/url") { baseUrl = it }
        FormField("API key (stored app-private; never in config.toml or the environment)", apiKey, tag = "provider/key") { apiKey = it }
        FormField("Model ID", modelId, tag = "provider/model") { modelId = it }
        if (saved != null && saved.baseUrl.isNotEmpty()) {
            Card {
                KitText("Saved: ${saved.name} → ${saved.baseUrl}", TextMuted, 12, FontWeight.Medium)
                KitText(
                    if (saved.hasKey) "API key stored (app-private)" else "No API key stored",
                    TextMuted, 12, FontWeight.Medium
                )
            }
        }
        FilledButton("Save provider", AccentSlate, tag = "provider/save") {
            // setProvider persists, then REBUILDS the core (SQLite + MCP):
            // keep it off the main thread.
            scope.launch {
                val saved = withContext(Dispatchers.IO) {
                    runCatching {
                        bridge.setProvider(
                            name = name.trim(),
                            baseUrl = baseUrl.trim(),
                            apiKey = apiKey.trim(),
                            model = modelId.trim(),
                        )
                    }
                }
                saved.onSuccess {
                    result = "Saved — your rung is on the ladder (real order below); " +
                        "the built-in free rungs answer first unless you reorder."
                    runCatching { bridge.appendEvent("provider.saved", name.trim()) }
                    rungs = runCatching { bridge.ladderRungs() }.getOrDefault(rungs)
                }.onFailure { e ->
                    result = "Save failed: ${e.message}"
                }
            }
        }
        result?.let {
            Card { KitText(it, if (it.startsWith("Save failed")) Danger else AccentGreen, 13, FontWeight.Bold) }
        }

        OnDeviceModelSection(bridge) {
            rungs = runCatching { bridge.ladderRungs() }.getOrDefault(rungs)
        }

        SectionLabel("LADDER ORDER · TRY TOP TO BOTTOM · OFFLINE LAST", AccentSlate)
        rungs.forEach { rung ->
            ListRow(
                letter = if (rung.builtin) "B" else rung.id.firstOrNull()?.uppercase() ?: "R",
                accent = if (rung.id == "offline") TextMuted else AccentGreen,
                title = rung.id,
                subtitle = rung.desc,
                tag = "rung/${rung.id}"
            )
            if (rung.id != "offline") {
                rungHealth[rung.id]?.let { h ->
                    if (h.consecutiveFailures > 0u || h.cooldownSecs > 0uL) {
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Dot(if (h.cooldownSecs > 0uL) Danger else AccentOrange)
                            Spacer(Modifier.size(8.dp))
                            KitText(
                                buildString {
                                    append("health: ${h.consecutiveFailures} failure(s)")
                                    if (h.cooldownSecs > 0uL) append(" · cooldown ${h.cooldownSecs}s")
                                    h.lastError?.let { append(" · last: ${it.take(80)}") }
                                },
                                if (h.cooldownSecs > 0uL) Danger else AccentOrange,
                                11,
                                FontWeight.Medium
                            )
                        }
                    }
                }
                if (rung.id == "on-device") {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Chip("ON THIS PHONE", AccentGreen)
                        Spacer(Modifier.size(8.dp))
                        KitText("always tried first — no network", TextMuted, 11, FontWeight.Medium)
                    }
                } else {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        OutlineButton("Up", AccentSlate, tag = "rung/up/${rung.id}") { moveRung(rung.id, -1) }
                        OutlineButton("Down", AccentSlate, tag = "rung/down/${rung.id}") { moveRung(rung.id, +1) }
                        OutlineButton(
                            if (testing == rung.id) "Testing…" else "Test",
                            AccentOrange,
                            tag = "rung/test/${rung.id}"
                        ) { testRung(rung.id) }
                    }
                }
            }
            reports[rung.id]?.checks?.forEach { check ->
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Dot(if (check.ok) AccentGreen else Danger)
                    Spacer(Modifier.size(8.dp))
                    KitText(
                        "${check.name} (${check.ms} ms): ${check.detail}",
                        if (check.ok) AccentGreen else Danger,
                        11,
                        FontWeight.Medium
                    )
                }
            }
        }
        FilledButton("Test every rung", AccentOrange, tag = "nettest/run-all") {
            rungs.forEach { testRung(it.id) }
        }
        Card {
            KitText(
                "INTERNET permission: ${if (hasInternet) "granted" else "DENIED — no network call can succeed"}",
                if (hasInternet) AccentGreen else Danger,
                13,
                FontWeight.Bold
            )
        }
        FilledButton("Copy report", AccentSlate, tag = "nettest/copy") {
            clipboard.setText(AnnotatedString(reportText()))
        }
    }
}

/** 18 — Approval rules: live since phase 5 — the five risky patterns ask first, read-only runs free, your rules are stored and shown here. */
@Composable
fun ApprovalRulesScreen(bridge: Bridge, onMenu: () -> Unit) {
    var rules by remember { mutableStateOf(runCatching { bridge.rules() }.getOrDefault(emptyList())) }
    var adding by remember { mutableStateOf(false) }
    var pattern by remember { mutableStateOf("") }
    var decision by remember { mutableStateOf("deny") }

    ScreenScaffold("Approvals", AccentSlate, onMenu) {
        SectionLabel("LIVE · RISKY COMMANDS ASK FIRST · READ-ONLY RUNS FREE", AccentSlate)
        Card {
            KitText("Built-in ask-first patterns", TextPrimary, 13, FontWeight.SemiBold)
            KitText("rm -rf · git push · git commit · git reset --hard · curl | sh", TextMuted, 12, FontWeight.Medium)
            KitText("Read-only (ls, cat, git status, …) never asks. Every decision lands in the Live trace.", TextMuted, 12, FontWeight.Medium)
            val folder = runCatching { bridge.sandboxDir() }.getOrDefault("")
            if (folder.isNotEmpty()) KitText("Sandbox folder: $folder", TextMuted, 12, FontWeight.Medium)
        }
        if (rules.isEmpty()) {
            Card { KitText("No rules yet.", TextMuted, 13, FontWeight.Medium) }
        }
        rules.forEach { rule ->
            ListRow(
                letter = rule.decision.first().uppercase(),
                accent = if (rule.decision == "deny") Danger else AccentGreen,
                title = rule.pattern,
                subtitle = "decision: ${rule.decision}",
                tag = "rule/${rule.id}"
            )
            OutlineButton("Delete", Danger, tag = "rule/delete/${rule.id}") {
                runCatching { bridge.deleteRule(rule.id) }
                rules = runCatching { bridge.rules() }.getOrDefault(rules)
            }
        }
        if (adding) {
            Card(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                FormField("Pattern (e.g. rm -rf*)", pattern, tag = "rule/pattern") { pattern = it }
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    DecisionToggle(Modifier.weight(1f), "allow", decision == "allow", AccentGreen, "rule/decision/allow") { decision = "allow" }
                    DecisionToggle(Modifier.weight(1f), "deny", decision == "deny", Danger, "rule/decision/deny") { decision = "deny" }
                }
                FilledButton("Add rule", AccentSlate, tag = "rule/save") {
                    if (pattern.isNotBlank()) {
                        runCatching { bridge.addRule(pattern.trim(), decision) }
                        pattern = ""
                        adding = false
                        rules = runCatching { bridge.rules() }.getOrDefault(rules)
                    }
                }
            }
        } else {
            FilledButton("Add rule", AccentSlate, tag = "rule/add") { adding = true }
        }
    }
}

/** One half-width allow/deny choice chip. */
@Composable
private fun DecisionToggle(modifier: Modifier, label: String, selected: Boolean, accent: Color, tag: String, onClick: () -> Unit) {
    Box(
        modifier
            .height(48.dp)
            .clip(androidx.compose.foundation.shape.RoundedCornerShape(14.dp))
            .background(if (selected) tinted(accent) else Surface)
            .border(1.dp, if (selected) accent else Line, androidx.compose.foundation.shape.RoundedCornerShape(14.dp))
            .clickable(onClick = onClick)
            .testTag(tag),
        contentAlignment = Alignment.Center
    ) {
        KitText(label, if (selected) accent else TextMuted, 14, FontWeight.Bold)
    }
}

/** 19 — About: only true statements. */
@Composable
fun AboutScreen(bridge: Bridge, onMenu: () -> Unit) {
    val info = remember { bridge.appInfo() }
    val profile = remember { runCatching { bridge.permissionsProfile() }.getOrDefault("unknown") }
    val events = remember { runCatching { bridge.eventCount() }.getOrDefault(0u) }
    val context = LocalContext.current

    ScreenScaffold("About", AccentSlate, onMenu) {
        Card(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            KitText("${info.name} ${ai.astrid.app.BuildConfig.VERSION_NAME}", TextPrimary, 16, FontWeight.Bold)
            KitText(info.tagline, TextMuted, 13, FontWeight.Medium)
            KitText("versionCode ${ai.astrid.app.BuildConfig.VERSION_CODE} (major × 10M + minor × 10k + phase × 100 + fix)", TextMuted, 12, FontWeight.Medium)
            KitText(
                if (info.version == ai.astrid.app.BuildConfig.VERSION_NAME)
                    "Core version: ${info.version} (same source as this screen)"
                else "Core version: ${info.version} — STALE CORE, rebuild the arm64 lib",
                if (info.version == ai.astrid.app.BuildConfig.VERSION_NAME) TextMuted else Danger,
                12, FontWeight.Medium
            )
            KitText("Permission profile: $profile", TextMuted, 12, FontWeight.Medium)
            KitText("Audit log: $events events", TextMuted, 12, FontWeight.Medium)
        }
        SectionLabel("UPDATES", AccentSlate)
        var update by remember { mutableStateOf<UpdateState>(UpdateState.Idle) }
        val scope = rememberCoroutineScope()
        Card(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            when (val state = update) {
                UpdateState.Idle -> {
                    KitText("Check the public release page for a newer build.", TextMuted, 12, FontWeight.Medium)
                    OutlineButton("Check for updates", AccentSlate, tag = "about/check-update") {
                        update = UpdateState.Checking
                        scope.launch {
                            update = try {
                                val found = withContext(Dispatchers.IO) { Updater.check(info.version) }
                                if (found == null) UpdateState.UpToDate else UpdateState.Available(found)
                            } catch (e: Updater.NoRelease) {
                                UpdateState.Failed("No published release on GitHub yet.")
                            } catch (e: Exception) {
                                UpdateState.Failed(e.message ?: e::class.simpleName ?: "check failed")
                            }
                        }
                    }
                }
                UpdateState.Checking ->
                    KitText("Checking ${Updater.REPO}…", TextMuted, 12, FontWeight.Medium)
                UpdateState.UpToDate -> {
                    KitText("v${info.version} is the latest release.", AccentGreen, 12, FontWeight.Bold)
                    OutlineButton("Check again", AccentSlate, tag = "about/check-update") {
                        update = UpdateState.Idle
                    }
                }
                is UpdateState.Available -> {
                    KitText("${state.release.tag} is available.", TextPrimary, 13, FontWeight.Bold)
                    if (state.release.notes.isNotBlank()) {
                        KitText(state.release.notes.lines().take(6).joinToString("\n"), TextMuted, 11, FontWeight.Medium)
                    }
                    KitText(
                        if (state.release.sha256 == null) "This release publishes no sha256; the download is not verified."
                        else "sha256 published — the download is verified before install.",
                        TextMuted, 11, FontWeight.Medium
                    )
                    OutlineButton("Download ${state.release.tag}", AccentOrange, tag = "about/download-update") {
                        update = UpdateState.Downloading(0, 0)
                        scope.launch {
                            update = try {
                                val dest = File(Updater.updatesDir(context), state.release.apkName)
                                withContext(Dispatchers.IO) {
                                    Updater.download(state.release.apkUrl, dest) { done, total ->
                                        update = UpdateState.Downloading(done, total)
                                    }
                                }
                                val published = state.release.sha256
                                if (published != null && Updater.sha256(dest) != published) {
                                    dest.delete()
                                    UpdateState.Failed("download does not match the published sha256")
                                } else {
                                    UpdateState.Ready(dest)
                                }
                            } catch (e: Exception) {
                                UpdateState.Failed(e.message ?: e::class.simpleName ?: "download failed")
                            }
                        }
                    }
                }
                is UpdateState.Downloading -> {
                    val pct = if (state.total > 0) (state.done * 100 / state.total).toInt() else -1
                    KitText(
                        if (pct >= 0) "Downloading… $pct%" else "Downloading… ${state.done / 1024} KiB",
                        TextMuted, 12, FontWeight.Medium
                    )
                }
                is UpdateState.Ready -> {
                    val compatible = remember(state.apk) {
                        runCatching { Updater.sameSigner(context, state.apk) }.getOrDefault(true)
                    }
                    if (!compatible) {
                        KitText("Downloaded ${state.apk.name}, but it is signed with a different key than this copy.", Danger, 12, FontWeight.Bold)
                        KitText(
                            "Android will refuse it. Uninstall Astrid once (that clears local data), then install this file — or open the release page and install from there.",
                            TextMuted, 12, FontWeight.Medium
                        )
                        OutlineButton("Open release page", AccentOrange, tag = "about/release-page") {
                            runCatching {
                                context.startActivity(
                                    android.content.Intent(
                                        android.content.Intent.ACTION_VIEW,
                                        android.net.Uri.parse("https://github.com/lewiseinstein15-Tech/astrid/releases/latest")
                                    )
                                )
                            }
                        }
                    } else {
                    KitText("Downloaded ${state.apk.name}. Android will ask before installing.", TextPrimary, 12, FontWeight.Bold)
                    OutlineButton("Install", AccentGreen, tag = "about/install-update") {
                        val fallback = Updater.installIntent(context, state.apk)
                        if (fallback != null) {
                            runCatching { context.startActivity(fallback) }
                            update = UpdateState.Failed(
                                "Allow \"install unknown apps\" for Astrid, then tap Install again."
                            )
                        }
                    }
                    }
                }
                is UpdateState.Failed -> {
                    KitText(state.reason, Danger, 12, FontWeight.Medium)
                    OutlineButton("Try again", AccentSlate, tag = "about/check-update") {
                        update = UpdateState.Idle
                    }
                }
            }
        }
        SectionLabel("LAST PROBLEM", AccentSlate)
        val problem = remember {
            runCatching { ai.astrid.app.Diagnostics.lastProblem(context) }
                .getOrDefault("diagnostics unavailable")
        }
        // Phase 6: the headline says whether anything actually crashed, so
        // five system reclaims do not read as five failures.
        val verdict = remember {
            runCatching { ai.astrid.app.Diagnostics.verdict(context) }
                .getOrDefault("")
        }
        var copied by remember { mutableStateOf(false) }
        Card(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (verdict.isNotEmpty()) {
                KitText(
                    verdict,
                    TextMuted, 12, FontWeight.Medium,
                    modifier = Modifier.testTag("about/verdict"),
                )
            }
            KitText(
                problem,
                TextPrimary, 12, FontWeight.Medium,
                modifier = Modifier.testTag("about/last-problem"),
            )
            OutlineButton("Copy report", AccentSlate, tag = "about/copy-report") {
                ai.astrid.app.Diagnostics.copyReport(context)
                copied = true
            }
            if (copied) {
                KitText("Report copied — paste it back in the chat.", AccentGreen, 12, FontWeight.Medium)
            }
            KitText(
                "Crashes, UI freezes (>3 s), and why the last process died are recorded " +
                    "in app-private storage the moment they happen.",
                TextMuted, 12, FontWeight.Medium
            )
        }
    }
}

/** 20 — Capabilities (Build 1): the radar-K registry, synced from the core
 * at boot and persisted in SQLite. The app reports itself: built, partial,
 * minimal AND absent rows — statuses are docs/audit.md truths, rendered
 * verbatim, with every built entry naming its proving tests. */
@Composable
fun CapabilitiesScreen(bridge: Bridge, onMenu: () -> Unit) {
    val caps = remember { runCatching { bridge.capabilities() }.getOrDefault(emptyList()) }
    val envelopes = remember { runCatching { bridge.envelopeCount() }.getOrDefault(0u) }

    ScreenScaffold("Capabilities", AccentSlate, onMenu) {
        Card {
            KitText("Capability registry · ${caps.size} entries", TextPrimary, 14, FontWeight.Bold)
            KitText(
                "radar-K snapshot, synced from the core at boot; statuses are docs/audit.md truths. " +
                    "radar-Q envelope stream: $envelopes events persisted.",
                TextMuted, 12, FontWeight.Medium
            )
        }
        if (caps.isEmpty()) {
            Card { KitText("Registry unavailable (core not attached).", TextMuted, 13, FontWeight.Medium) }
        }
        listOf("built", "partial", "minimal", "absent").forEach { status ->
            val rows = caps.filter { it.status == status }
            if (rows.isNotEmpty()) {
                SectionLabel("${status.uppercase()} · ${rows.size}", AccentSlate)
                rows.forEach { c ->
                    ListRow(
                        letter = c.name.firstOrNull()?.uppercase() ?: "?",
                        accent = AccentSlate,
                        title = c.name,
                        subtitle = "${c.category} · ${c.module}" + if (c.enabled) "" else " · not built",
                        tag = "capability/${c.id}"
                    )
                    Card(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        KitText(c.description, TextMuted, 12, FontWeight.Medium)
                        if (c.tests.isNotEmpty()) {
                            KitText("Proven by: ${c.tests.joinToString(", ")}", TextMuted, 11, FontWeight.Medium)
                        }
                        KitText(c.evidence, TextMuted, 11, FontWeight.Medium)
                    }
                }
            }
        }
    }
}
