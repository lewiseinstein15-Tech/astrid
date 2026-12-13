package ai.astrid.app.ui

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import ai.astrid.app.R
import ai.astrid.app.TurnService
import java.io.File
import java.security.MessageDigest
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import uniffi.astrid_ffi.Bridge
import uniffi.astrid_ffi.ChatMessageRecord

/**
 * Screen 01 "Chat" — REAL, and shaped exactly like the 01-chat mockup:
 * step bar Plan·Execute·Check·Verify·Complete; the Plan card and agent
 * updates rendered from the core's REAL receipt stream (no ids, no demo
 * rows); the composer as one card — input on top, below it the + button,
 * the model chip (kilo-auto/free) and the send button on the right, with
 * imePadding so the keyboard never covers it. Attachments picked via SAF or
 * captured by the camera become chips above the input; Send sends the
 * message with the files; the bubble shows them; the same sha256 is one chip.
 */

/** One attachment waiting above the input. */
data class AttachedFile(
    val name: String,
    val bytes: Long,
    val sha256: String,
    val path: String,
    val isPhoto: Boolean,
)

/** Copy a picked uri into app cache and describe it for the chip row. */
fun attachFromUri(context: android.content.Context, uri: Uri): AttachedFile? = runCatching {
    val name = (uri.lastPathSegment ?: "file.bin").substringAfterLast('/').ifEmpty { "file.bin" }
    // one directory per pick: the file keeps its original name (it becomes
    // the upload name and the bubble chip), isolation comes from the dir
    val dir = File(File(context.cacheDir, "picks"), System.currentTimeMillis().toString()).apply { mkdirs() }
    val dest = File(dir, name)
    context.contentResolver.openInputStream(uri)?.use { input ->
        dest.outputStream().use { output -> input.copyTo(output) }
    } ?: return null
    val sha = MessageDigest.getInstance("SHA-256")
        .digest(dest.readBytes())
        .joinToString("") { "%02x".format(it) }
    AttachedFile(name, dest.length(), sha, dest.absolutePath, isPhoto = false)
}.getOrNull()

/** Describe an already-on-disk capture (photo) for the chip row. */
fun attachFromFile(file: File): AttachedFile? = runCatching {
    if (!file.exists()) return null
    val sha = MessageDigest.getInstance("SHA-256")
        .digest(file.readBytes())
        .joinToString("") { "%02x".format(it) }
    AttachedFile(file.name, file.length(), sha, file.absolutePath, isPhoto = true)
}.getOrNull()

/** The same file (same sha256) shows once, never twice. */
fun attachAdd(list: List<AttachedFile>, file: AttachedFile): List<AttachedFile> =
    if (list.any { it.sha256 == file.sha256 }) list else list + file

fun bytesLabel(bytes: Long): String = when {
    bytes >= 1_048_576 -> "%.1f MB".format(bytes / 1_048_576.0)
    bytes >= 1024 -> "%.1f KB".format(bytes / 1024.0)
    else -> "$bytes B"
}

/**
 * The fresh-conversation hero (#3): an agent reporting for duty with its
 * LIVE runtime facts — provider ladder, backend, memory, tools, skills,
 * approval profile — plus starter prompts that fill the composer on tap,
 * and quick actions. Every value comes from `bridge.readyState()` (read
 * from the core session itself), so the card can never drift into
 * marketing copy; if the call fails, the old one-line hint remains.
 */
@Composable
fun ReadyHero(
    bridge: Bridge,
    onStarter: (String) -> Unit,
    onNewChat: () -> Unit,
    onOpenMemory: () -> Unit,
) {
    val rs = remember { runCatching { bridge.readyState() }.getOrNull() }
    Card(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (rs == null) {
            KitText(
                "Say hello, or hand me real work. Everything runs in the Rust core on this device.",
                TextMuted, 14, FontWeight.Medium
            )
            return@Card
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Dot(AccentGreen)
            Spacer(Modifier.width(8.dp))
            KitText(
                "${'$'}{rs.agentName.uppercase()} · READY FOR WORK",
                AccentGreen, 16, FontWeight.Bold, spacing = 2,
                modifier = Modifier.testTag("hero/title")
            )
        }
        KitText(rs.greetingLine, TextMuted, 13, FontWeight.Normal)
        SectionLabel("RUNTIME · LIVE", AccentGreen)
        val facts = listOf(
            "provider" to rs.providerDesc,
            "backend" to rs.backend,
            "memory" to "${'$'}{rs.memoryPages} pages",
            "tools" to "${'$'}{rs.toolCount} registered",
            "skills" to "${'$'}{rs.skillCount} bundled",
            "profile" to rs.profile,
        )
        for ((label, value) in facts) {
            Row {
                KitText(label, TextMuted, 12, FontWeight.Medium)
                Spacer(Modifier.width(8.dp))
                KitText(value, TextPrimary, 12, FontWeight.Medium)
            }
        }
        SectionLabel("STARTERS · TAP TO FILL", AccentGreen)
        for (starter in rs.starters) {
            Box(
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .background(tinted(AccentGreen))
                    .clickable { onStarter(starter) }
                    .padding(horizontal = 10.dp, vertical = 7.dp)
                    .testTag("hero/starter")
            ) {
                KitText(starter, AccentGreen, 13, FontWeight.Medium)
            }
        }
        SectionLabel("QUICK ACTIONS", AccentOrange)
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(
                Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .background(tinted(AccentOrange))
                    .clickable { onNewChat() }
                    .padding(horizontal = 10.dp, vertical = 6.dp)
                    .testTag("hero/new-chat")
            ) {
                KitText("＋ new chat", AccentOrange, 12, FontWeight.SemiBold)
            }
            Box(
                Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .background(tinted(AccentOrange))
                    .clickable { onOpenMemory() }
                    .padding(horizontal = 10.dp, vertical = 6.dp)
                    .testTag("hero/open-memory")
            ) {
                KitText("❐ memory", AccentOrange, 12, FontWeight.SemiBold)
            }
        }
    }
}

@Composable
fun ChatScreen(
    bridge: Bridge,
    chatEpoch: Int = 0,
    onMenu: () -> Unit = {},
    onModelClick: () -> Unit = {},
    onNewChat: () -> Unit = {},
    onOpenMemory: () -> Unit = {}
) {
    val context = LocalContext.current
    val info = remember { bridge.appInfo() }
    var messages by remember { mutableStateOf(loadMessages(bridge)) }
    var sending by remember { mutableStateOf(false) }
    var pendingSend by remember { mutableStateOf<String?>(null) }
    // Phase 6: a process that dies mid-turn leaves a marker; the chat says so
    // once instead of letting the answer vanish without a word.
    var interruptedNote by remember { mutableStateOf<String?>(null) }
    var interruptedRequest by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) {
            ai.astrid.app.Diagnostics.takeInterruptedTurn(context)?.let { marker ->
                interruptedNote = "Astrid was stopped at " +
                    ai.astrid.app.Diagnostics.interruptedAt(marker) +
                    " while this turn was running. The turn did not finish."
                interruptedRequest = ai.astrid.app.Diagnostics.interruptedRequest(marker)
            }
        }
    }
    // The user's own row, shown the moment they hit send: the store only
    // gains it when the turn lands, so a long turn used to answer into an
    // empty transcript with no question above it.
    var pendingUser by remember { mutableStateOf<ChatMessageRecord?>(null) }
    var attachments by remember { mutableStateOf(listOf<AttachedFile>()) }
    var attachOpen by remember { mutableStateOf(false) }
    // Finished turns, keyed by the assistant message they produced: the plan
    // trace stays with its answer and scrolls away with it.
    var traces by remember { mutableStateOf(mapOf<Long, TurnTrace>()) }
    var pendingCameraFile by remember { mutableStateOf<File?>(null) }
    var composerText by remember { mutableStateOf("") }
    // Phase 4: honest fallback receipt — why a non-first ladder rung served
    // the last turn (null when the first rung served).
    var fallbackReason by remember { mutableStateOf<String?>(null) }
    // A send that threw (core wedged, store gone) used to vanish: the bubble
    // closed and nothing took its place. Say it in the chat, where it happened.
    var sendError by remember { mutableStateOf<String?>(null) }
    // The face celebrates for a moment when a turn lands, then goes back to
    // resting. The word stays "Ready" so the status line never lies.
    var justSucceeded by remember { mutableStateOf(false) }
    LaunchedEffect(traces.size) {
        if (traces.isEmpty()) return@LaunchedEffect
        justSucceeded = true
        delay(1_600)
        justSucceeded = false
    }
    // Phase 4: long turns promote to a foreground service. The rationale is
    // asked once EVER — a per-composition flag re-popped the dialog on every
    // app start, blocking the screen mid-turn (the v0.1.5 complaint). The
    // choice survives restarts; clear the app data to be asked again.
    val uiPrefs = remember {
        context.getSharedPreferences("astrid-ui", android.content.Context.MODE_PRIVATE)
    }
    var rationaleAsked by remember { mutableStateOf(uiPrefs.getBoolean("turn_rationale_ack", false)) }
    var rationaleAccepted by remember { mutableStateOf(uiPrefs.getBoolean("turn_rationale_accept", false)) }
    var servicePromoted by remember { mutableStateOf(false) }
    var showTurnRationale by remember { mutableStateOf(false) }
    // 0.1.6.2 STEP 4: the live turn stream. Deltas land in the core's
    // in-memory ring; this state mirrors it for ONE growing agent message.
    val stream = remember { TurnStreamState() }
    var streamSeq by remember { mutableStateOf(0L) }
    var turnStartedAtMs by remember { mutableStateOf(0L) }
    // The ring has two readers while a turn ends (the poller's last pass and
    // the send's tail drain). Both used to read the same cursor and fold the
    // same events, so the tail of an answer could land twice. One lock, one
    // cursor, one fold at a time.
    val drainLock = remember { Mutex() }
    suspend fun drainOnce() {
        drainLock.withLock {
            val envelope = withContext(Dispatchers.IO) { readTurnStream(bridge, streamSeq) }
            if (envelope != null) streamSeq = foldTurnStream(envelope, stream, streamSeq)
        }
    }

    // Reload whenever a new chat starts or a session is opened.
    LaunchedEffect(chatEpoch) {
        messages = loadMessages(bridge)
    }
    // The send runs the REAL core turn with the attachments; every state
    // write stays inside composition so the transcript always reflects the
    // Rust store.
    LaunchedEffect(pendingSend) {
        val text = pendingSend ?: return@LaunchedEffect
        // A new turn starts here: clear the previous turn's plan, narration,
        // tools and answer BEFORE `sending` starts the poller (a reset after
        // the first poll would drop events the cursor already passed), and
        // jump the cursor to the ring's head so nothing older replays into
        // this bubble.
        sendError = null
        stream.reset()
        stream.goal = text
        // Which assistant messages existed before this turn: the trace may
        // only ride the one this turn produces, never overwrite an older
        // answer's plan.
        val assistantIdsBefore = messages.filter { it.role == "assistant" }.map { it.id }.toSet()
        streamSeq = withContext(Dispatchers.IO) { streamHead(bridge) }
        turnStartedAtMs = System.currentTimeMillis()
        pendingUser = ChatMessageRecord(
            id = -System.nanoTime(),
            sessionId = 0L,
            role = "user",
            text = text,
            provider = "",
            createdAt = 0uL,
            files = attachments.map { it.name },
        )
        sending = true
        val paths = attachments.map { it.path }
        // The bridge call blocks for the whole turn (Rust block_on + HTTP);
        // on Dispatchers.Main it would freeze compose for the duration
        // (AppNotIdleException, ANR on a device with a slow provider).
        withContext(Dispatchers.IO) { ai.astrid.app.Diagnostics.markTurnStart(context, text) }
        val outcome = withContext(Dispatchers.IO) {
            runCatching { bridge.sendMessageWithFiles(text, paths) }
        }
        withContext(Dispatchers.IO) { ai.astrid.app.Diagnostics.clearTurn(context) }
        outcome.onSuccess { reply ->
            // Phase 4: keep the honest fallback receipt from the reply.
            fallbackReason = reply.fallbackReason
        }
        outcome.onFailure { e ->
            runCatching { bridge.appendEvent("chat.error", "${e::class.simpleName}: ${e.message}") }
            sendError = e.message ?: e::class.simpleName
        }
        attachments = emptyList()
        // The header flips to Ready the moment the turn ENDS — not when the
        // transcript finishes refreshing: loadMessages hops to IO and back,
        // so a reply could land on screen while `sending` was still true for
        // a frame (the InstallAndRun evidence race, turn 2).
        sending = false
        // Drain the tail of the ring before freezing the trace, so the last
        // narration line and the answer's final delta are in the snapshot.
        drainOnce()
        val finished = stream.snapshot()
        val stored = loadMessages(bridge)
        messages = stored
        pendingUser = reconcilePending(pendingUser, stored)
        traceTargetId(assistantIdsBefore, messages)?.let { id ->
            traces = traces + (id to finished)
            val reply = messages.firstOrNull { it.id == id }?.text
            if (!reply.isNullOrBlank()) {
                // A notification is cosmetic; it must never fail a turn.
                runCatching { ai.astrid.app.TurnNotifier.done(context, reply) }
            }
        }
        pendingSend = null
    }
    // 0.1.6.2: poll the live stream while a turn runs — 60 ms cadence on
    // Dispatchers.IO, never the main thread, never the core mutex (the ring
    // is lock-free from the poller's perspective). The tail lands after the
    // turn ends (turn_completed + the final flush).
    LaunchedEffect(sending) {
        if (!sending) return@LaunchedEffect
        while (isActive && sending) {
            val before = streamSeq
            drainOnce()
            stream.thoughtSeconds = ((System.currentTimeMillis() - turnStartedAtMs) / 1000).toInt()
            // Fast while tokens flow, slow while the model is still thinking:
            // an idle turn used to cross the bridge 16 times a second for
            // nothing, which costs battery and wakes the UI thread.
            delay(if (streamSeq != before) 60 else 180)
        }
        drainOnce()
    }
    // Phase 4: a turn still working after the promote delay moves to the
    // foreground service so Android cannot kill it mid-task. Short turns —
    // and every test turn — finish before the delay fires and stay background.
    LaunchedEffect(sending) {
        if (!sending) {
            if (servicePromoted) {
                TurnService.stop(context)
                servicePromoted = false
            }
            return@LaunchedEffect
        }
        delay(TurnService.PROMOTE_DELAY_MS)
        if (!sending) return@LaunchedEffect
        when {
            !rationaleAsked -> showTurnRationale = true
            rationaleAccepted -> {
                runCatching { TurnService.start(context) }
                servicePromoted = true
            }
        }
    }

    // SAF pick: opens at once from the attach menu; result becomes a chip.
    val filePicker = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri ->
        if (uri != null) {
            attachFromUri(context, uri)?.let { picked ->
                attachments = attachAdd(attachments, picked)
                runCatching { bridge.appendEvent("attach.picked", picked.name) }
            }
        }
        attachOpen = false
    }
    // Camera capture: written app-privately via FileProvider, then a chip.
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { ok ->
        val file = pendingCameraFile
        if (ok && file != null && file.exists()) {
            attachFromFile(file)?.let { picked ->
                attachments = attachAdd(attachments, picked)
                runCatching { bridge.recordPhoto(file.absolutePath) }
                runCatching { bridge.appendEvent("attach.photo", picked.name) }
            }
        } else if (!ok) {
            file?.delete()
        }
        pendingCameraFile = null
        attachOpen = false
    }

    val listState = rememberLazyListState()
    val imeBottom = WindowInsets.ime.getBottom(LocalDensity.current)
    // Follow the newest content only while the reader is at the bottom. Once
    // they scroll up to re-read, the transcript must not yank them back on the
    // next token — the old code scrolled on every new message regardless.
    var following by remember { mutableStateOf(true) }
    LaunchedEffect(listState) {
        snapshotFlow {
            val info = listState.layoutInfo
            val last = info.visibleItemsInfo.lastOrNull()
            last == null || (last.index >= info.totalItemsCount - 1 &&
                last.offset + last.size <= info.viewportEndOffset + 8)
        }.collect { atBottom -> if (atBottom) following = true }
    }
    LaunchedEffect(listState) {
        snapshotFlow { listState.isScrollInProgress }.collect { scrolling ->
            if (scrolling) {
                val info = listState.layoutInfo
                val last = info.visibleItemsInfo.lastOrNull()
                val atBottom = last == null || (last.index >= info.totalItemsCount - 1 &&
                    last.offset + last.size <= info.viewportEndOffset + 8)
                following = atBottom
            }
        }
    }
    LaunchedEffect(messages.size, imeBottom) {
        if (messages.isNotEmpty() && following) {
            listState.animateScrollToItem(messages.lastIndex)
        }
    }
    // The live bubble is the last item and grows without changing the item
    // count, so the effect above never fires for it. Track the growth of that
    // item and scroll by exactly the new pixels: the answer stays pinned to the
    // bottom without a jump, and only while [following] is true.
    LaunchedEffect(listState) {
        var lastHeight = 0
        snapshotFlow {
            listState.layoutInfo.visibleItemsInfo.lastOrNull()?.size ?: 0
        }.collect { height ->
            if (following && height > lastHeight && height != 0) {
                listState.scrollBy((height - lastHeight).toFloat())
            }
            lastHeight = height
        }
    }

    fun takePhoto() {
        runCatching {
            val dir = File(context.filesDir, "photos").apply { mkdirs() }
            val file = File(dir, "photo_${System.currentTimeMillis()}.jpg")
            pendingCameraFile = file
            val uri = androidx.core.content.FileProvider.getUriForFile(
                context, "ai.astrid.app.fileprovider", file
            )
            camera.launch(uri)
        }
    }

    Column(
        Modifier
            .fillMaxSize()
            .background(Bg)
            .testTag("screen/Chat")
    ) {
        // The face says what the turn is doing; the word beside it is the
        // same sentence in one word.
        val avatarState = when {
            sendError != null -> AvatarState.ERROR
            justSucceeded && !sending -> AvatarState.SUCCESS
            stream.awaitingApproval -> AvatarState.ALERT
            sending && stream.toolCards.isNotEmpty() -> AvatarState.WORKING
            sending && stream.answer.isNotEmpty() -> AvatarState.SPEAKING
            sending -> AvatarState.THINKING
            else -> AvatarState.IDLE
        }
        Header(onMenu, avatarState, avatarWord(avatarState))
        StepBar(current = 1)

        LazyColumn(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .padding(horizontal = 16.dp),
            state = listState,
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            item { CoreCard(info, bridge.greeting()) }
            interruptedNote?.let { note ->
                item {
                    Card(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .testTag("chat/interrupted"),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Dot(AccentOrange)
                            Spacer(Modifier.width(8.dp))
                            KitText(note, TextMuted, 12, FontWeight.Medium, modifier = Modifier.weight(1f))
                            // Retry is the user's decision, not the app's: the
                            // turn died, so nothing was applied — but it may
                            // have had side effects, so never resend silently.
                            interruptedRequest?.let { request ->
                                KitText(
                                    "Retry", AccentOrange, 12, FontWeight.SemiBold,
                                    modifier = Modifier
                                        .testTag("chat/interrupted-retry")
                                        .clickable {
                                            interruptedNote = null
                                            interruptedRequest = null
                                            pendingSend = request
                                        }
                                )
                                Spacer(Modifier.width(10.dp))
                            }
                            KitText(
                                "Dismiss", AccentOrange, 12, FontWeight.SemiBold,
                                modifier = Modifier
                                    .testTag("chat/interrupted-dismiss")
                                    .clickable {
                                        interruptedNote = null
                                        interruptedRequest = null
                                    }
                            )
                        }
                    }
                }
            }
            if (messages.isEmpty()) {
                item {
                    ReadyHero(
                        bridge = bridge,
                        onStarter = { composerText = it },
                        onNewChat = onNewChat,
                        onOpenMemory = onOpenMemory,
                    )
                }
            }
            items(
                messages + listOfNotNull(pendingUser),
                key = { it.id },
                contentType = { "message" },
            ) { msg ->
                MessageRow(msg, trace = traces[msg.id])
            }
            if (sending) {
                item {
                    val anyStream = stream.answer.isNotEmpty() || stream.reasoning.isNotEmpty() ||
                        stream.narration.isNotEmpty() || stream.toolCards.isNotEmpty() ||
                        stream.todos.isNotEmpty()
                    if (anyStream) {
                        // 0.1.6.2: ONE growing agent message — THINKING block
                        // (live, collapses), narration, TOOL CARDS, answer.
                        LiveTurnBubble(stream)
                    } else {
                        Row(
                            Modifier.testTag("chat/thinking"),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Dot(AccentOrange)
                            KitText("Astrid is thinking…", TextMuted, 13, FontWeight.Medium)
                        }
                    }
                }
            }
            item { Spacer(Modifier.height(4.dp)) }
        }

        // 0.1.6.2 STEP 3: the status line — current state, rung, seconds,
        // approval waits. A turn NEVER waits invisibly.
        val status = statusText(stream, stream.thoughtSeconds)
        if (sending && status != null) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp)
                    .testTag("chat/status")
            ) {
                Dot(AccentOrange)
                Spacer(Modifier.width(6.dp))
                KitText(status, TextMuted, 11, FontWeight.Medium)
            }
        }

        sendError?.let { error ->
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp)
                    .testTag("chat/send-error")
            ) {
                KitText("Could not send: $error", Danger, 11, FontWeight.Medium)
            }
        }
        // Phase 4: honest fallback receipt — why a non-first ladder rung
        // served the last turn. Shown under the transcript, muted, verbatim.
        fallbackReason?.let { reason ->
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp)
                    .testTag("receipt/fallback")
            ) {
                KitText("fallback: $reason", TextMuted, 11, FontWeight.Medium)
            }
        }

        // Composer card (01-chat): input on top; +, model chip, send right.
        Column(
            Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .imePadding()
                .padding(horizontal = 16.dp, vertical = 8.dp)
        ) {
            Box(
                Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(22.dp))
                    .background(Surface)
                    .border(1.dp, Line, RoundedCornerShape(22.dp))
                    .padding(horizontal = 12.dp, vertical = 10.dp)
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (attachments.isNotEmpty()) {
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .padding(bottom = 4.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            attachments.forEachIndexed { index, file ->
                                AttachmentChip(
                                    file = file,
                                    tag = "attach/chip/$index",
                                    onRemove = {
                                        attachments = attachments.filterIndexed { i, _ -> i != index }
                                    }
                                )
                            }
                        }
                    }
                    InputBox(
                        value = composerText,
                        hint = "Ask Astrid",
                        tag = "chat/input",
                        modifier = Modifier.fillMaxWidth()
                    ) { composerText = it }
                    Row(
                        Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Box(
                            Modifier
                                .size(44.dp)
                                .clip(CircleShape)
                                .border(1.dp, Line, CircleShape)
                                .clickable { attachOpen = true }
                                .testTag("composer/attach"),
                            contentAlignment = Alignment.Center
                        ) {
                            KitText("+", TextPrimary, 22, FontWeight.Bold)
                        }
                        Box(
                            Modifier
                                .height(44.dp)
                                .clip(RoundedCornerShape(22.dp))
                                .background(tinted(AccentOrange))
                                .clickable(onClick = onModelClick)
                                .testTag("composer/model")
                                .padding(horizontal = 14.dp),
                            contentAlignment = Alignment.Center
                        ) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                KitText(providerChipLabel(bridge), AccentOrange, 14, FontWeight.SemiBold)
                                Spacer(Modifier.width(6.dp))
                                IconChevronDown(AccentOrange)
                            }
                        }
                        Spacer(Modifier.weight(1f))
                        if (sending) {
                            // 0.1.6.2 STEP 3: Stop ALWAYS works — it cancels
                            // the live turn (the loop checks between deltas).
                            Box(
                                Modifier
                                    .size(44.dp)
                                    .clip(CircleShape)
                                    .background(AccentOrange)
                                    .clickable { runCatching { bridge.stopTurn() } }
                                    .testTag("chat/stop"),
                                contentAlignment = Alignment.Center
                            ) {
                                Box(
                                    Modifier
                                        .size(14.dp)
                                        .clip(RoundedCornerShape(3.dp))
                                        .background(Bg)
                                )
                            }
                        } else {
                            Box(
                                Modifier
                                    .size(44.dp)
                                    .clip(CircleShape)
                                    .background(if (composerText.isNotBlank()) AccentOrange else Line)
                                    .clickable(enabled = composerText.isNotBlank()) {
                                        val text = composerText.trim()
                                        composerText = ""
                                        pendingSend = text
                                    }
                                    .testTag("chat/send"),
                                contentAlignment = Alignment.Center
                            ) {
                                IconSend(if (composerText.isNotBlank()) Bg else TextMuted)
                            }
                        }
                    }
                }
            }
        }
    }

    if (attachOpen) {
        AttachMenu(
            onNewChat = {
                attachOpen = false
                onNewChat()
            },
            onUploadFile = { filePicker.launch("*/*") },
            onTakePhoto = { takePhoto() },
            onClose = { attachOpen = false }
        )
    }

    if (showTurnRationale) {
        TurnRationaleDialog(
            onAccept = {
                showTurnRationale = false
                uiPrefs.edit().putBoolean("turn_rationale_ack", true)
                    .putBoolean("turn_rationale_accept", true).apply()
                rationaleAsked = true
                rationaleAccepted = true
                // The turn that triggered the dialog is usually still running;
                // promote now. Later turns promote without asking again.
                if (sending) {
                    runCatching { TurnService.start(context) }
                    servicePromoted = true
                }
            },
            onDecline = {
                showTurnRationale = false
                uiPrefs.edit().putBoolean("turn_rationale_ack", true)
                    .putBoolean("turn_rationale_accept", false).apply()
                rationaleAsked = true
                rationaleAccepted = false
            }
        )
    }
}

private fun loadMessages(bridge: Bridge): List<ChatMessageRecord> =
    runCatching { bridge.recentMessages(200u) }.getOrDefault(emptyList())

/**
 * The chip label is the model the ladder will actually serve:
 * the configured model, else the provider name, else the built-in
 * kilo-auto/free automatic rung.
 */
fun providerChipLabel(bridge: Bridge): String {
    val provider = runCatching { bridge.provider() }.getOrNull()
    return when {
        provider != null && provider.baseUrl.isNotEmpty() && provider.model.isNotEmpty() -> provider.model
        provider != null && provider.baseUrl.isNotEmpty() -> provider.name
        else -> "kilo-auto/free"
    }
}

/** The core card: every string comes from Rust through the bridge. */
@Composable
private fun CoreCard(info: uniffi.astrid_ffi.AppInfo, greeting: String) {
    Card {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Image(
                painter = painterResource(R.drawable.logo_mark),
                contentDescription = null,
                modifier = Modifier.size(20.dp)
            )
            Spacer(Modifier.width(8.dp))
            KitText("${info.name} core", TextPrimary, 14, FontWeight.Bold)
            Spacer(Modifier.weight(1f))
            Chip("v" + info.version, AccentOrange)
        }
        KitText(greeting, TextMuted, 12, FontWeight.Medium)
    }
}

/**
 * Drop the optimistic user row once the store holds it. A send that threw
 * before persisting leaves it in place, so the words the user typed do not
 * vanish with the error.
 */
fun reconcilePending(
    pending: ChatMessageRecord?,
    stored: List<ChatMessageRecord>,
): ChatMessageRecord? {
    if (pending == null) return null
    val persisted = stored.any { it.role == "user" && it.text == pending.text }
    return if (persisted) null else pending
}

/**
 * The assistant message a finished turn produced, or null when it produced
 * none. Picking "the last assistant message" instead would overwrite an
 * older answer's plan whenever a turn stored no reply of its own.
 */
fun traceTargetId(before: Set<Long>, after: List<ChatMessageRecord>): Long? =
    after.lastOrNull { it.role == "assistant" && it.id !in before }?.id

/**
 * One transcript row — user bubbles right-aligned (design), files as chips.
 * An assistant row carries the plan trace of the turn that produced it, so
 * the work scrolls with the answer instead of pinning to the top of the chat.
 */
@Composable
fun MessageRow(msg: ChatMessageRecord, trace: TurnTrace? = null) {
    val isUser = msg.role == "user"
    Column(
        Modifier
            .fillMaxWidth()
            .testTag("msg/${msg.role}")
    ) {
        if (!isUser && trace != null) {
            TurnTraceCard(trace)
            Spacer(Modifier.height(6.dp))
        }
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            if (!isUser) {
                Dot(AccentOrange)
                KitText("Astrid", TextMuted, 11, FontWeight.Bold)
                if (msg.provider.isNotEmpty()) Chip(msg.provider, AccentGreen)
            } else {
                Spacer(Modifier.weight(1f))
                KitText("You", TextMuted, 11, FontWeight.Bold)
                Dot(AccentSlate)
            }
        }
        Spacer(Modifier.height(4.dp))
        Box(
            Modifier
                .fillMaxWidth()
                .clip(
                    RoundedCornerShape(
                        topStart = 16.dp, topEnd = 16.dp,
                        bottomEnd = if (isUser) 4.dp else 16.dp,
                        bottomStart = if (isUser) 16.dp else 4.dp
                    )
                )
                .background(if (isUser) BubbleUser else Surface)
                .border(1.dp, Line, RoundedCornerShape(16.dp))
                .padding(12.dp)
        ) {
            Column {
                if (isUser) {
                    KitText(msg.text, TextPrimary, 14, FontWeight.Medium)
                } else {
                    // Model answers are markdown; paint them as such.
                    MarkdownText(msg.text)
                }
                if (msg.files.isNotEmpty()) {
                    Spacer(Modifier.height(6.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        msg.files.forEach { name ->
                            Chip(name, AccentOrange)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AttachmentChip(file: AttachedFile, tag: String, onRemove: () -> Unit) {
    Row(
        Modifier
            .clip(RoundedCornerShape(12.dp))
            .background(tinted(AccentBlue))
            .border(1.dp, AccentBlue.copy(alpha = 0.4f), RoundedCornerShape(12.dp))
            .padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp)
            .testTag(tag),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        Column {
            KitText(file.name.take(24), TextPrimary, 12, FontWeight.SemiBold)
            KitText(bytesLabel(file.bytes), TextMuted, 10, FontWeight.Medium)
        }
        Box(
            Modifier
                .size(24.dp)
                .clip(CircleShape)
                .clickable(onClick = onRemove)
                .testTag(tag.replace("chip", "remove")),
            contentAlignment = Alignment.Center
        ) {
            KitText("×", TextMuted, 16, FontWeight.Bold)
        }
    }
}

/** Attach menu (03-attach-menu): New chat / Upload file / Take photo. */
@Composable
private fun AttachMenu(
    onNewChat: () -> Unit,
    onUploadFile: () -> Unit,
    onTakePhoto: () -> Unit,
    onClose: () -> Unit
) {
    Box(Modifier.fillMaxSize().clickable(onClick = onClose).background(Bg.copy(alpha = 0.55f))) {
        Column(
            Modifier
                .align(Alignment.BottomStart)
                .padding(start = 16.dp, bottom = 120.dp)
                .width(230.dp)
                .clip(RoundedCornerShape(16.dp))
                .background(Surface)
                .border(1.dp, Line, RoundedCornerShape(16.dp))
                .padding(6.dp)
        ) {
            MenuItem("New chat", "new-chat", AccentOrange, { IconChat(AccentOrange) }, onNewChat)
            MenuItem("Upload file", "upload-file", AccentBlue, { IconUpload(AccentBlue) }, onUploadFile)
            MenuItem("Take photo", "take-photo", AccentGreen, { IconCamera(AccentGreen) }, onTakePhoto)
        }
    }
}

@Composable
private fun MenuItem(
    label: String,
    tag: String,
    accent: Color,
    icon: @Composable () -> Unit,
    onClick: () -> Unit
) {
    Row(
        Modifier
            .fillMaxWidth()
            .height(48.dp)
            .clickable(onClick = onClick)
            .testTag("attach/$tag")
            .padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Box(
            Modifier.size(32.dp).clip(RoundedCornerShape(10.dp)).background(tinted(accent)),
            contentAlignment = Alignment.Center
        ) { icon() }
        KitText(label, TextPrimary, 14, FontWeight.Medium)
    }
}

/** The word that rides beside the avatar. */
fun avatarWord(state: AvatarState): String = when (state) {
    AvatarState.THINKING -> "Thinking"
    AvatarState.WORKING -> "Working"
    AvatarState.SPEAKING -> "Speaking"
    AvatarState.ALERT -> "Needs you"
    AvatarState.ERROR -> "Error"
    // Success keeps the word "Ready" — the face celebrates, the status is honest.
    else -> "Ready"
}

@Composable
private fun Header(onMenu: () -> Unit, avatar: AvatarState, word: String) {
    Row(
        Modifier
            .fillMaxWidth()
            .background(Bg)
            .statusBarsPadding()
            .height(56.dp)
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        Box(
            Modifier
                .size(44.dp)
                .clip(RoundedCornerShape(12.dp))
                .clickable(onClick = onMenu)
                .testTag("header/menu"),
            contentAlignment = Alignment.Center
        ) { IconMenu() }
        Spacer(Modifier.width(10.dp))
        Image(
            painter = painterResource(R.drawable.logo_mark),
            contentDescription = "Astrid logo — star with orbit",
            modifier = Modifier.size(24.dp)
        )
        Spacer(Modifier.width(8.dp))
        KitText("Astrid", TextPrimary, 18, FontWeight.Bold)
        Spacer(Modifier.weight(1f))
        AvatarPill(avatar, word)
    }
}
