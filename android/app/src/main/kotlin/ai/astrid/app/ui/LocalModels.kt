package ai.astrid.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.astrid_ffi.BackendProbe
import uniffi.astrid_ffi.Bridge
import uniffi.astrid_ffi.LocalModelRecord
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/**
 * Downloads catalog models into app-private storage. Resumes a partial file
 * with a Range request, so a dropped Wi-Fi connection costs the remaining
 * bytes, not the whole 270–490 MB.
 */
object LocalModelDownloader {
    data class Files(val gguf: File, val tokenizer: File)

    fun dir(base: String, id: String): File = File(base, id)

    suspend fun download(
        base: String,
        model: LocalModelRecord,
        onProgress: suspend (Long, Long) -> Unit,
    ): Files = withContext(Dispatchers.IO) {
        val dir = dir(base, model.id).apply { mkdirs() }
        // #6: check the disk BEFORE the download, not after filling it. A
        // half-full phone should fail with an honest message, not with a
        // truncated .part that later reads as a corrupted model.
        val stat = android.os.StatFs(dir.absolutePath)
        val free = stat.availableBytes
        val need = model.bytes + 16_000_000L // the tokenizer and write slack
        if (free < need) {
            throw IOException(
                "Not enough space for ${'$'}{model.name}: need ${'$'}{mb(need)}, " +
                "have ${'$'}{mb(free)} free"
            )
        }
        val gguf = File(dir, "${model.id}.gguf")
        val tokenizer = File(dir, "tokenizer.json")
        fetch(model.ggufUrl, gguf, onProgress)
        fetch(model.tokenizerUrl, tokenizer, null)
        Files(gguf, tokenizer)
    }

    fun delete(base: String, id: String) {
        dir(base, id).deleteRecursively()
    }

    private suspend fun fetch(
        url: String,
        dest: File,
        onProgress: (suspend (Long, Long) -> Unit)?,
    ) {
        val part = File(dest.path + ".part")
        var have = if (part.isFile) part.length() else 0L
        val conn = (URL(url).openConnection() as HttpURLConnection).apply {
            connectTimeout = 30_000
            readTimeout = 60_000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "Astrid-Android")
            if (have > 0) setRequestProperty("Range", "bytes=$have-")
        }
        try {
            val code = conn.responseCode
            if (code == 416 && part.renameTo(dest)) return
            if (code != 200 && code != 206) {
                throw IOException("HTTP $code while downloading ${dest.name}")
            }
            val resumed = code == 206
            if (!resumed) {
                part.delete()
                have = 0
            }
            val total = conn.contentLengthLong.let { len ->
                if (len <= 0) -1 else len + if (resumed) have else 0
            }
            conn.inputStream.use { input ->
                FileOutputStream(part, resumed).use { out ->
                    val buffer = ByteArray(64 * 1024)
                    var reported = 0L
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        out.write(buffer, 0, n)
                        have += n
                        if (onProgress != null && have - reported > 1_000_000) {
                            onProgress(have, total)
                            reported = have
                        }
                    }
                }
            }
            onProgress?.invoke(have, total)
            if (!part.renameTo(dest)) throw IOException("could not finalize ${dest.name}")
        } finally {
            conn.disconnect()
        }
    }
}

private fun mb(bytes: Long): String = String.format("%.0f MB", bytes / 1_000_000.0)

/**
 * Settings > Providers > on-device model. Downloads are explicit (the user
 * taps Download), run on the IO dispatcher, and the model is read in place
 * from app-private storage — no copy, no network after install.
 */
@Composable
fun OnDeviceModelSection(bridge: Bridge, onLadderChanged: () -> Unit) {
    var models by remember {
        mutableStateOf(runCatching { bridge.localModels() }.getOrDefault(emptyList()))
    }
    var backend by remember {
        mutableStateOf(runCatching { bridge.backendInfo().kind }.getOrDefault("native"))
    }
    var progress by remember { mutableStateOf<Map<String, Pair<Long, Long>>>(emptyMap()) }
    var busy by remember { mutableStateOf<String?>(null) }
    var message by remember { mutableStateOf<String?>(null) }
    var testReply by remember { mutableStateOf<Pair<String, String>?>(null) }
    val scope = rememberCoroutineScope()
    // The core owns the path so `installed` always matches what it can load.
    // If it is unavailable, say so — downloading into a guessed directory is
    // how a 271 MB file ends up somewhere the core never looks.
    var modelsDir by remember { mutableStateOf(runCatching { bridge.localModelsDir() }.getOrNull()) }
    // The card below used to assert the server was answering whenever the
    // backend was openhands. On a phone pointed at 127.0.0.1 that was false.
    var probe by remember { mutableStateOf<BackendProbe?>(null) }

    LaunchedEffect(backend) {
        if (backend == "openhands") {
            val url = runCatching { bridge.backendInfo().baseUrl }.getOrDefault("")
            probe = withContext(Dispatchers.IO) {
                runCatching { bridge.probeBackend(url) }.getOrNull()
            }
        } else {
            probe = null
        }
    }

    fun refresh() {
        models = runCatching { bridge.localModels() }.getOrDefault(models)
        backend = runCatching { bridge.backendInfo().kind }.getOrDefault(backend)
        modelsDir = runCatching { bridge.localModelsDir() }.getOrNull()
        onLadderChanged()
    }

    SectionLabel("ON-DEVICE MODEL · RUNS HERE · NO NETWORK", AccentGreen)
    val anyInstalled = models.any { it.installed }
    if (backend == "openhands" && anyInstalled) {
        // The agent server answers with its own model; the local rung is only
        // consulted by the native agent. Without this line "I downloaded it
        // and nothing changed" looks like a broken download.
        Card {
            val reachable = probe?.reachable
            KitText(
                when (reachable) {
                    null -> "Checking the agent server…"
                    true -> "The OpenHands agent server is answering"
                    false -> "The agent server is not reachable"
                },
                if (reachable == false) Danger else AccentAmber,
                14,
                FontWeight.Bold
            )
            KitText(
                if (reachable == false) {
                    "Turns are failing: ${probe?.detail}. Switch to the native agent to chat " +
                        "with the on-device model."
                } else {
                    "Turns go to the server and its model, so this on-device model is never asked. " +
                        "Switch to the native agent to chat with it on the phone."
                },
                TextMuted, 12, FontWeight.Medium
            )
            FilledButton("Use the native agent", AccentAmber, tag = "local/use-native") {
                if (busy != null) return@FilledButton
                scope.launch {
                    busy = "backend"
                    message = null
                    val res = withContext(Dispatchers.IO) {
                        runCatching {
                            bridge.configureBackend(
                                kind = "native",
                                baseUrl = "",
                                model = "",
                                sessionKey = "",
                                llmKey = "",
                            )
                        }
                    }
                    res.onSuccess { message = "Native agent active — the on-device model answers now." }
                        .onFailure { message = "Could not switch: ${it.message}" }
                    busy = null
                    refresh()
                }
            }
        }
    }
    models.forEach { model ->
        Card {
            Row(verticalAlignment = Alignment.CenterVertically) {
                KitText(model.name, TextPrimary, 15, FontWeight.Bold)
                Spacer(Modifier.weight(1f))
                val label = when {
                    model.active -> "IN USE"
                    model.installed -> "DOWNLOADED"
                    else -> mb(model.bytes.toLong())
                }
                Chip(label, if (model.active) AccentGreen else TextMuted)
            }
            KitText(model.note, TextMuted, 12, FontWeight.Medium)
            if (model.active) {
                KitText(
                    if (backend == "openhands") "Selected — but the OpenHands server answers right now."
                    else "Selected — the ladder asks this model first.",
                    AccentGreen, 12, FontWeight.Bold
                )
            }
            if (busy == model.id) {
                val (done, total) = progress[model.id] ?: (0L to -1L)
                val fraction = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else 0f
                Box(
                    Modifier
                        .fillMaxWidth()
                        .height(6.dp)
                        .clip(RoundedCornerShape(3.dp))
                        .background(Line)
                ) {
                    Box(
                        Modifier
                            .fillMaxWidth(fraction)
                            .height(6.dp)
                            .background(AccentGreen)
                    )
                }
                KitText(
                    if (total > 0) "${mb(done)} of ${mb(total)}" else "${mb(done)} downloaded",
                    TextMuted, 11, FontWeight.Medium
                )
            }
            // One action per row: FilledButton fills the width, so two of them
            // in a Row left the second one with zero width.
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                when {
                    !model.installed -> FilledButton(
                        if (busy == model.id) "Downloading…" else "Download ${mb(model.bytes.toLong())}",
                        AccentGreen,
                        tag = "local/download/${model.id}"
                    ) {
                        val dir = modelsDir
                        if (busy != null) return@FilledButton
                        if (dir == null) {
                            message = "Storage is not ready — reopen Settings and try again."
                            return@FilledButton
                        }
                        scope.launch {
                            busy = model.id
                            message = null
                            try {
                                val files = LocalModelDownloader.download(dir, model) { done, total ->
                                    withContext(Dispatchers.Main) {
                                        progress = progress + (model.id to (done to total))
                                    }
                                }
                                val updated = withContext(Dispatchers.IO) {
                                    bridge.installLocalModel(model.id, files.gguf.path, files.tokenizer.path)
                                }
                                models = updated
                                val warmMs = runCatching {
                                    withContext(Dispatchers.IO) { bridge.warmLocalModel() }
                                }.getOrNull()
                                message = if (warmMs != null) {
                                    "${model.name} downloaded, selected and loaded in " +
                                        "${warmMs.toDouble() / 1000.0}s — ask it something in Chat."
                                } else {
                                    "${model.name} downloaded and selected — ask it something in Chat."
                                }
                                refresh()
                            } catch (e: Exception) {
                                message = "Download failed: ${e.message ?: e::class.simpleName}"
                            } finally {
                                busy = null
                                progress = progress - model.id
                            }
                        }
                    }

                    !model.active -> FilledButton("Use this model", AccentGreen, tag = "local/use/${model.id}") {
                        val dir = modelsDir
                        if (busy != null) return@FilledButton
                        if (dir == null) {
                            message = "Storage is not ready — reopen Settings and try again."
                            return@FilledButton
                        }
                        scope.launch {
                            busy = model.id
                            message = null
                            val res = withContext(Dispatchers.IO) {
                                runCatching {
                                    val folder = LocalModelDownloader.dir(dir, model.id)
                                    bridge.installLocalModel(
                                        model.id,
                                        File(folder, "${model.id}.gguf").path,
                                        File(folder, "tokenizer.json").path,
                                    )
                                }
                            }
                            res.onSuccess {
                                models = it
                                val warmMs = runCatching {
                                    withContext(Dispatchers.IO) { bridge.warmLocalModel() }
                                }.getOrNull()
                                message = if (warmMs != null) {
                                    "${model.name} is in use and loaded in ${warmMs.toDouble() / 1000.0}s."
                                } else {
                                    "${model.name} is in use now."
                                }
                            }
                                .onFailure { message = "Could not activate: ${it.message}" }
                            busy = null
                            refresh()
                        }
                    }

                    else -> OutlineButton("Turn off", TextMuted, tag = "local/remove/${model.id}") {
                        if (busy != null) return@OutlineButton
                        scope.launch {
                            busy = model.id
                            val res = withContext(Dispatchers.IO) { runCatching { bridge.removeLocalModel() } }
                            res.onSuccess { models = it; message = "On-device model turned off (files kept)." }
                                .onFailure { message = "Could not turn off: ${it.message}" }
                            busy = null
                            refresh()
                        }
                    }
                }
                // Only the active model can be tested: `local_test` runs
                // exactly what the ladder will ask.
                if (model.active) {
                    OutlineButton(
                        if (busy == "test/${model.id}") "Asking the model…" else "Test this model",
                        AccentBlue,
                        tag = "local/test/${model.id}"
                    ) {
                        if (busy != null) return@OutlineButton
                        scope.launch {
                            busy = "test/${model.id}"
                            testReply = null
                            val res = withContext(Dispatchers.IO) {
                                runCatching { bridge.localTest("Say hello in one short sentence.") }
                            }
                            res.onSuccess {
                                // The rate is the number that decides whether
                                // chat is usable: a reply is 80–200 tokens, so
                                // 1 tok/s is a three-minute answer.
                                val secs = it.ms.toDouble() / 1000.0
                                val rate = if (secs > 0.0) it.tokens.toDouble() / secs else 0.0
                                val verdict = when {
                                    rate >= 8.0 -> ""
                                    rate >= 2.0 -> " · slow for chat"
                                    else -> " · too slow for chat on this phone"
                                }
                                testReply = model.id to
                                    "\"${it.text}\" — ${it.tokens} tokens in ${"%.1f".format(secs)}s " +
                                    "(${"%.1f".format(rate)} tok/s)$verdict"
                            }.onFailure { message = "Test failed: ${it.message}" }
                            busy = null
                        }
                    }
                }
                if (model.installed) {
                    OutlineButton("Delete files", Danger, tag = "local/delete/${model.id}") {
                        if (busy != null) return@OutlineButton
                        scope.launch {
                            busy = model.id
                            // Deleting the files of the ACTIVE model must also
                            // clear the config, or the rung keeps pointing at
                            // a path that no longer exists.
                            val res = withContext(Dispatchers.IO) {
                                runCatching {
                                    if (model.active) bridge.removeLocalModel()
                                    LocalModelDownloader.delete(
                                        modelsDir ?: return@runCatching emptyList(),
                                        model.id,
                                    )
                                    bridge.localModels()
                                }
                            }
                            res.onSuccess {
                                models = it
                                testReply = null
                                message = "${model.name} deleted from this phone."
                            }.onFailure { message = "Could not delete: ${it.message}" }
                            busy = null
                            refresh()
                        }
                    }
                }
                testReply?.takeIf { it.first == model.id }?.let { (_, reply) ->
                    KitText(reply, AccentBlue, 12, FontWeight.Medium)
                }
            }
        }
    }
    if (modelsDir == null) {
        Card {
            KitText("Storage path unavailable", Danger, 13, FontWeight.Bold)
            KitText(
                "The core has not attached yet, so downloads are disabled. Reopen Settings.",
                TextMuted, 12, FontWeight.Medium
            )
            OutlineButton("Recheck", AccentSlate, tag = "local/recheck") { refresh() }
        }
    }
    message?.let {
        Card {
            KitText(
                it,
                if (it.contains("failed", true) || it.contains("Could not", true)) Danger else AccentGreen,
                13,
                FontWeight.Bold
            )
        }
    }
    Card {
        KitText(
            "Runs entirely on this phone — no account, no network after the download. " +
                "A 0.5B model is best for chat, summaries and simple commands; " +
                "multi-step tool use is unreliable. Nothing is copied: the core reads " +
                "the files in app-private storage.",
            TextMuted, 12, FontWeight.Medium
        )
    }
}
