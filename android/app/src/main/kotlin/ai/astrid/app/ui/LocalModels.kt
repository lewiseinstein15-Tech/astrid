package ai.astrid.app.ui

import android.content.Context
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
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
    var progress by remember { mutableStateOf<Map<String, Pair<Long, Long>>>(emptyMap()) }
    var busy by remember { mutableStateOf<String?>(null) }
    var message by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    // The core owns the path so `installed` always matches what it can load.
    val modelsDir = remember {
        runCatching { bridge.localModelsDir() }
            .getOrElse { File(context.filesDir, "models").path }
    }

    fun refresh() {
        models = runCatching { bridge.localModels() }.getOrDefault(models)
        onLadderChanged()
    }

    SectionLabel("ON-DEVICE MODEL · RUNS HERE · NO NETWORK", AccentGreen)
    models.forEach { model ->
        Card {
            Row(verticalAlignment = Alignment.CenterVertically) {
                KitText(model.name, TextPrimary, 15, FontWeight.Bold)
                Spacer(Modifier.weight(1f))
                val label = when {
                    model.active -> "ACTIVE"
                    model.installed -> "DOWNLOADED"
                    else -> mb(model.bytes.toLong())
                }
                Chip(label, if (model.active) AccentGreen else TextMuted)
            }
            KitText(model.note, TextMuted, 12, FontWeight.Medium)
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
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                when {
                    !model.installed -> FilledButton(
                        if (busy == model.id) "Downloading…" else "Download ${mb(model.bytes.toLong())}",
                        AccentGreen,
                        tag = "local/download/${model.id}"
                    ) {
                        if (busy != null) return@FilledButton
                        scope.launch {
                            busy = model.id
                            message = null
                            try {
                                val files = LocalModelDownloader.download(modelsDir, model) { done, total ->
                                    withContext(Dispatchers.Main) {
                                        progress = progress + (model.id to (done to total))
                                    }
                                }
                                val updated = withContext(Dispatchers.IO) {
                                    bridge.installLocalModel(model.id, files.gguf.path, files.tokenizer.path)
                                }
                                models = updated
                                message = "${model.name} installed — the ladder tries it first."
                                onLadderChanged()
                            } catch (e: Exception) {
                                message = "Download failed: ${e.message ?: e::class.simpleName}"
                            } finally {
                                busy = null
                                progress = progress - model.id
                            }
                        }
                    }

                    !model.active -> {
                        FilledButton("Use on-device", AccentGreen, tag = "local/use/${model.id}") {
                            if (busy != null) return@FilledButton
                            scope.launch {
                                busy = model.id
                                message = null
                                val res = withContext(Dispatchers.IO) {
                                    runCatching {
                                        val dir = LocalModelDownloader.dir(modelsDir, model.id)
                                        bridge.installLocalModel(
                                            model.id,
                                            File(dir, "${model.id}.gguf").path,
                                            File(dir, "tokenizer.json").path,
                                        )
                                    }
                                }
                                res.onSuccess { models = it; message = "On-device model is active." }
                                    .onFailure { message = "Could not activate: ${it.message}" }
                                busy = null
                                onLadderChanged()
                            }
                        }
                        OutlineButton("Delete", Danger, tag = "local/delete/${model.id}") {
                            if (busy != null) return@OutlineButton
                            LocalModelDownloader.delete(modelsDir, model.id)
                            message = "${model.name} deleted from this phone."
                            refresh()
                        }
                    }

                    else -> OutlineButton("Remove", Danger, tag = "local/remove/${model.id}") {
                        if (busy != null) return@OutlineButton
                        scope.launch {
                            busy = model.id
                            val res = withContext(Dispatchers.IO) { runCatching { bridge.removeLocalModel() } }
                            res.onSuccess { models = it; message = "On-device model turned off (files kept)." }
                                .onFailure { message = "Could not remove: ${it.message}" }
                            busy = null
                            onLadderChanged()
                        }
                    }
                }
            }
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
