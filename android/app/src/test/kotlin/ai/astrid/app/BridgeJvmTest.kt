package ai.astrid.app

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import uniffi.astrid_ffi.Bridge

/**
 * Bridge smoke tests on the desktop JVM: the SAME generated Kotlin bindings
 * the APK ships, driven against a host build of libastrid_ffi.so through
 * JNA. Includes a real chat turn with an attachment — computed by the core.
 */
class BridgeJvmTest {
    /**
     * The version gradle parsed from the VERSION file is handed to tests as
     * the astrid.version system property; the Rust core must report the same
     * value, or the single-source chain (VERSION file → gradle → build.rs)
     * is broken.
     */
    private val version: String =
        requireNotNull(System.getProperty("astrid.version")) { "astrid.version property not set by gradle" }

    @Test
    fun coreAnswersThroughGeneratedBindings() {
        val bridge = Bridge()
        val info = bridge.appInfo()
        assertEquals("Astrid", info.name)
        assertEquals(version, info.version, "core version must equal the VERSION file")
        assertTrue(info.tagline.isNotBlank())
        assertTrue(
            bridge.greeting().contains(info.version),
            "greeting must carry the core version"
        )
    }

    @Test
    fun localModelsListsTheCatalogWithoutDownloads() {
        val dir = File(System.getProperty("java.io.tmpdir"), "astrid-jvm-local-${System.nanoTime()}")
        dir.mkdirs()
        val bridge = Bridge.withCore(
            dbPath = dir.resolve("astrid.db").absolutePath,
            dataDir = dir.resolve("core").absolutePath,
        )
        val models = bridge.localModels()
        val names = models.map { it.name }
        assertTrue(names.any { it.contains("SmolLM2 360M") }, "catalog must offer SmolLM2 360M")
        assertTrue(names.any { it.contains("Qwen2.5 0.5B") }, "catalog must offer Qwen2.5 0.5B")
        assertTrue(models.size >= 2, "every catalog entry must be a real file")
        models.forEach {
            assertTrue(it.ggufUrl.startsWith("https://"), "download URL must be https")
            assertTrue(it.tokenizerUrl.startsWith("https://"))
            assertTrue(it.bytes > 100_000_000uL, "a phone model is at least ~100 MB")
            assertTrue(!it.installed && !it.active, "a fresh install has nothing downloaded")
        }
        assertTrue(
            bridge.ladderRungs().none { it.id == "on-device" },
            "no on-device rung before a model is installed"
        )
    }

    @Test
    fun installingAnOnDeviceModelMakesItTheFirstRung() {
        val dir = File(System.getProperty("java.io.tmpdir"), "astrid-jvm-local-${System.nanoTime()}")
        dir.mkdirs()
        val bridge = Bridge.withCore(
            dbPath = dir.resolve("astrid.db").absolutePath,
            dataDir = dir.resolve("core").absolutePath,
        )
        // The bridge validates that the files exist; the weights themselves
        // load lazily on the first turn, so stand-ins are enough here.
        val models = File(bridge.localModelsDir(), "smollm2-360m").apply { mkdirs() }
        val gguf = File(models, "smollm2-360m.gguf").apply { writeText("GGUF") }
        val tokenizer = File(models, "tokenizer.json").apply { writeText("{}") }

        val failure = runCatching {
            bridge.installLocalModel("smollm2-360m", "/nope/missing.gguf", tokenizer.path)
        }
        assertTrue(failure.isFailure, "a missing weights file must be rejected")
        assertTrue(failure.exceptionOrNull()!!.message!!.contains("not found"))

        val installed = bridge.installLocalModel("smollm2-360m", gguf.path, tokenizer.path)
        val entry = installed.single { it.id == "smollm2-360m" }
        assertTrue(entry.installed, "the files are where the core looks for them")
        assertTrue(entry.active, "the model is now active")
        assertEquals("on-device", bridge.ladderRungs().first().id, "the on-device rung is tried first")

        val removed = bridge.removeLocalModel()
        assertTrue(removed.none { it.active })
        assertTrue(bridge.ladderRungs().none { it.id == "on-device" })
    }

    @Test
    fun theConnectorsTokenReachesTheToolLayerAndCanBeRevoked() {
        val bridge = Bridge()
        assertTrue(!bridge.githubTokenPresent(), "nothing is connected yet")
        bridge.setGithubToken("gho_from_the_connector")
        assertTrue(bridge.githubTokenPresent(), "the tools must see the connector's token")
        bridge.setGithubToken(null)
        assertTrue(!bridge.githubTokenPresent(), "disconnecting must take it away again")
    }

    @Test
    fun uptimeIncreasesAcrossCalls() {
        val bridge = Bridge()
        val before = bridge.uptimeMs()
        Thread.sleep(25)
        assertTrue(bridge.uptimeMs() >= before, "uptime must be monotonic")
    }

    /**
     * Issue #11: MainActivity's onStop fires this on every backgrounding
     * and onTrimMemory fires it under pressure — with or without an
     * installed model, with or without a warm engine. It must be a cheap
     * no-op that never throws and never claims it dropped weights that
     * were not resident.
     */
    @Test
    fun unloadLocalModelIsASafeNoopWithNothingResident() {
        val bridge = Bridge()
        assertTrue(!bridge.unloadLocalModel(), "nothing is resident")
        assertTrue(!bridge.unloadLocalModel(), "stays a no-op when repeated")
    }

    @Test
    fun aChatTurnThroughTheFullCoreProducesAReply() {
        val dir = File(System.getProperty("java.io.tmpdir"), "astrid-jvm-chat-${System.nanoTime()}")
        dir.mkdirs()
        try {
            val bridge = Bridge.withCore(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
            )
            // Hermetic: the built-in keyless rungs are real network endpoints;
            // a JVM unit test must answer from the local kernel, never the net.
            bridge.setLadder(listOf("offline"))
            val reply = bridge.sendMessage("hi")
            // #5: the small-talk lane answers from a rotating pool, so the
            // exact wording varies — pin the CONTRACT, not one string: a
            // substantial reply from the local kernel, zero model calls.
            assertTrue(
                reply.reply.trim().length >= 8,
                "the kernel gate must answer small talk from the core, got: ${reply.reply}"
            )
            assertEquals(
                "local (no model)",
                reply.provider,
                "small talk is answered by the kernel gate, never by a provider"
            )

            val messages = bridge.recentMessages(10u)
            assertEquals(2, messages.size, "user + assistant persisted")
            assertEquals("user", messages[0].role)
            assertEquals("hi", messages[0].text)
            assertEquals("assistant", messages[1].role)
            assertTrue(messages[1].text == reply.reply)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun sendMessageWithFilesIngestsLinksAndDedupes() {
        val dir = File(System.getProperty("java.io.tmpdir"), "astrid-jvm-files-${System.nanoTime()}")
        dir.mkdirs()
        try {
            val bridge = Bridge.withCore(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
            )
            // Hermetic: "see attached" is a Task — keep the ladder offline.
            bridge.setLadder(listOf("offline"))
            val src = dir.resolve("brief.md")
            src.writeText("attachment body\n")
            val path = src.absolutePath
            bridge.sendMessageWithFiles("see attached", listOf(path, path))

            // same sha256 -> ONE upload row, ONE file on the bubble
            assertEquals(1, bridge.uploads().size)
            val messages = bridge.recentMessages(10u)
            assertEquals(2, messages.size)
            assertEquals(listOf("brief.md"), messages[0].files)
            assertTrue(messages[1].files.isEmpty())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun uploadsIngestThroughTheCoreAndPersist() {
        val dir = File(System.getProperty("java.io.tmpdir"), "astrid-jvm-upload-${System.nanoTime()}")
        dir.mkdirs()
        try {
            val bridge = Bridge.withCore(
                dbPath = dir.resolve("astrid.db").absolutePath,
                dataDir = dir.resolve("core").absolutePath,
            )
            val src = dir.resolve("note.md")
            src.writeText("# real file\nfrom the JVM test\n")
            val rec = bridge.ingestUpload("note.md", src.absolutePath)
            assertTrue(rec.bytes > 0uL, "ingested file must have bytes")
            assertEquals(64, rec.sha256.length, "sha256 recorded")
            val listed = bridge.uploads()
            assertTrue(listed.any { it.name == "note.md" && it.sha256 == rec.sha256 })
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun eventLogPersistsAcrossBridgeReopen() {
        val dir = File(System.getProperty("java.io.tmpdir"), "astrid-jvm-test-${System.nanoTime()}")
        dir.mkdirs()
        try {
            val db = File(dir, "astrid.db").absolutePath
            val first = Bridge.withStore(db)
            val written = first.appendEvent("test.kind", "hello from jvm")
            assertTrue(written.id > 0uL, "append must return the stored row id")

            val reopened = Bridge.withStore(db)
            val events = reopened.recentEvents(10u)
            assertTrue(
                events.any { it.kind == "test.kind" && it.text == "hello from jvm" },
                "row written before reopen must still be there"
            )
            assertTrue(
                events.count { it.kind == "core.boot" } >= 2,
                "every bridge open logs a core.boot event"
            )
        } finally {
            dir.deleteRecursively()
        }
    }

    /**
     * The settings screen shows this instead of assuming: a phone pointed at
     * 127.0.0.1 points at itself, and the old build said the server was
     * "answering" there while every turn failed on connect.
     */
    @Test
    fun probeBackendDistinguishesADeadPortFromALiveOne() {
        val bridge = Bridge()
        val dead = bridge.probeBackend("http://127.0.0.1:1")
        assertTrue(!dead.reachable, "a closed port must not read as reachable")

        java.net.ServerSocket(0, 1, java.net.InetAddress.getByName("127.0.0.1")).use { server ->
            val live = bridge.probeBackend("http://127.0.0.1:${server.localPort}")
            assertTrue(live.reachable, "a listening socket must read as reachable: ${live.detail}")
            assertTrue(live.ms < 3_000uL, "the probe must be fast, took ${live.ms} ms")
        }
    }
}
