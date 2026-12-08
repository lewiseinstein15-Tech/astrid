package ai.astrid.app.ui

import java.io.ByteArrayOutputStream
import java.io.File
import java.util.zip.CRC32
import java.util.zip.DeflaterOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

private val BG = 0xFF1C1917.toInt()
private val BODY = 0xFFF5EFEA.toInt()
private val ACCENT = 0xFFFB923C.toInt()

private fun blend(fg: Int, bg: Int, alpha: Float): Int {
    fun ch(shift: Int) = (((fg shr shift) and 0xFF) * alpha + ((bg shr shift) and 0xFF) * (1 - alpha)).toInt()
    return (0xFF shl 24) or (ch(16) shl 16) or (ch(8) shl 8) or ch(0)
}

private val PALETTE = AvatarPalette(
    body = BODY,
    bodyDim = blend(BODY, BG, 0.55f),
    eye = BG,
    accent = ACCENT,
    glow = ACCENT,
)

/** Run a machine forward in 16 ms frames. */
private fun AvatarMachine.run(ms: Float): AvatarMachine {
    var t = 0f
    while (t < ms) {
        tick(16f)
        t += 16f
    }
    return this
}

class AvatarTest {

    private fun pixels(state: AvatarState, ms: Float = 1200f): IntArray {
        val m = AvatarMachine().apply { setState(state) }.run(ms)
        return renderAvatar(m.params, m.timeMs, PALETTE)
    }

    private fun count(px: IntArray, color: Int) = px.count { it == color }

    @Test
    fun theBodyIsDitheredRatherThanFlat() {
        val px = pixels(AvatarState.IDLE)
        assertTrue("body pixels", count(px, BODY) > 80)
        assertTrue("dithered pixels", count(px, PALETTE.bodyDim) > 80)
    }

    @Test
    fun everyStatePaintsSomethingDistinct() {
        val frames = AvatarState.values().associateWith { pixels(it).toList() }
        val signatures = frames.mapValues { (_, px) -> px.hashCode() }
        assertEquals(
            "no two states share a frame",
            signatures.size,
            signatures.values.toSet().size,
        )
    }

    @Test
    fun transitionsEaseInsteadOfCutting() {
        val m = AvatarMachine()
        m.setState(AvatarState.THINKING)
        val before = m.params.eyeOpen
        m.tick(16f)
        val after = m.params.eyeOpen
        assertTrue("one frame moves part of the way", after < before)
        assertTrue("but never jumps the whole way", before - after < 0.25f)
    }

    @Test
    fun idleLifeIncludesBlinks() {
        val m = AvatarMachine()
        var min = 1f
        var t = 0f
        while (t < 12_000f) {
            m.tick(16f)
            t += 16f
            min = minOf(min, m.params.eyeOpen)
        }
        assertTrue("it blinks within twelve seconds (min $min)", min < 0.2f)
    }

    @Test
    fun blinkingIsNotMetronomic() {
        val m = AvatarMachine()
        val gaps = mutableListOf<Int>()
        var t = 0
        var last = -1
        var closed = false
        while (t < 40_000) {
            m.tick(16f)
            t += 16
            if (m.params.eyeOpen < 0.3f) {
                if (!closed) {
                    if (last >= 0) gaps += t - last
                    last = t
                    closed = true
                }
            } else if (m.params.eyeOpen > 0.7f) {
                closed = false
            }
        }
        assertTrue("several blinks", gaps.size >= 3)
        assertTrue("the interval varies: $gaps", gaps.toSet().size > 1)
    }

    @Test
    fun aPokeSquashesAndRecovers() {
        val m = AvatarMachine()
        m.poke()
        m.tick(32f)
        val squashed = m.params.squash
        m.run(1200f)
        assertTrue("squash on poke", squashed < -0.05f)
        assertTrue("recovers", m.params.squash > -0.15f)
    }

    @Test
    fun successSmilesWithHappyEyesAndSparkles() {
        val happy = pixels(AvatarState.SUCCESS)
        assertTrue("sparkles", count(happy, ACCENT) > 0)
        val idle = pixels(AvatarState.IDLE)
        // Happy eyes are arcs: fewer dark pixels than the full open eyes.
        assertTrue("arcs, not blocks", count(happy, BG) < count(idle, BG))
    }

    @Test
    fun errorCrossesTheEyes() {
        val m = AvatarMachine().apply { setState(AvatarState.ERROR) }.run(1200f)
        val px = renderAvatar(m.params, m.timeMs, PALETTE)
        // The centre of an eye is empty in an X but filled in an open eye.
        val centre = 12 * AVATAR_GRID + 12
        assertNotEquals(BG, px[centre])
        val idle = pixels(AvatarState.IDLE)
        assertTrue("the X leaves gaps", count(px, BG) < count(idle, BG))
    }

    @Test
    fun speakingMovesTheMouth() {
        val m = AvatarMachine().apply { setState(AvatarState.SPEAKING) }
        val mouths = mutableSetOf<List<Int>>()
        var t = 0f
        while (t < 1200f) {
            m.tick(16f)
            t += 16f
            val px = renderAvatar(m.params, m.timeMs, PALETTE)
            // The mouth band: everything below the eyes.
            mouths += (15 * AVATAR_GRID until 19 * AVATAR_GRID).map { px[it] }
        }
        assertTrue("the mouth takes several shapes (${mouths.size})", mouths.size > 3)
    }

    @Test
    fun renderingIsDeterministic() {
        val a = AvatarMachine().apply { setState(AvatarState.WORKING) }.run(900f)
        val b = AvatarMachine().apply { setState(AvatarState.WORKING) }.run(900f)
        assertTrue(a.params == b.params)
        assertTrue(renderAvatar(a.params, a.timeMs, PALETTE).contentEquals(renderAvatar(b.params, b.timeMs, PALETTE)))
    }

    /**
     * A contact sheet of every state at four moments — the picture this was
     * designed against. Written to `build/screenshots/avatar-sheet.png`.
     */
    @Test
    fun writesTheContactSheet() {
        val states = AvatarState.values()
        val moments = listOf(0f, 90f, 400f, 1400f)
        val cell = AVATAR_GRID * 8
        val pad = 6
        val width = moments.size * (cell + pad) + pad
        val height = states.size * (cell + pad) + pad
        val img = IntArray(width * height) { BG }
        states.forEachIndexed { row, state ->
            var elapsed = 0f
            val m = AvatarMachine()
            m.setState(state)
            moments.forEachIndexed { col, at ->
                while (elapsed < at) {
                    m.tick(16f)
                    elapsed += 16f
                }
                val px = renderAvatar(m.params, m.timeMs, PALETTE)
                for (y in 0 until AVATAR_GRID) {
                    for (x in 0 until AVATAR_GRID) {
                        val c = px[y * AVATAR_GRID + x]
                        if (c == 0) continue
                        for (dy in 0 until 8) for (dx in 0 until 8) {
                            val gx = pad + col * (cell + pad) + x * 8 + dx
                            val gy = pad + row * (cell + pad) + y * 8 + dy
                            img[gy * width + gx] = c
                        }
                    }
                }
            }
        }
        val out = File("build/screenshots").apply { mkdirs() }
        val file = File(out, "avatar-sheet.png")
        writePng(file, width, height, img)
        assertTrue(file.length() > 0)
    }
}

/** Minimal RGBA PNG writer: the test JVM has no java.awt. */
private fun writePng(file: File, w: Int, h: Int, argb: IntArray) {
    val raw = ByteArrayOutputStream()
    for (y in 0 until h) {
        raw.write(0)
        for (x in 0 until w) {
            val c = argb[y * w + x]
            raw.write((c shr 16) and 0xFF)
            raw.write((c shr 8) and 0xFF)
            raw.write(c and 0xFF)
            raw.write((c ushr 24) and 0xFF)
        }
    }
    val compressed = ByteArrayOutputStream()
    DeflaterOutputStream(compressed).use { it.write(raw.toByteArray()) }

    fun chunk(type: String, data: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        val len = data.size
        out.write(byteArrayOf((len ushr 24).toByte(), (len shr 16).toByte(), (len shr 8).toByte(), len.toByte()))
        val t = type.toByteArray(Charsets.US_ASCII)
        out.write(t)
        out.write(data)
        val crc = CRC32().apply { update(t); update(data) }.value
        out.write(byteArrayOf((crc ushr 24).toByte(), (crc shr 16).toByte(), (crc shr 8).toByte(), crc.toByte()))
        return out.toByteArray()
    }

    val ihdr = ByteArrayOutputStream().apply {
        write(byteArrayOf((w ushr 24).toByte(), (w shr 16).toByte(), (w shr 8).toByte(), w.toByte()))
        write(byteArrayOf((h ushr 24).toByte(), (h shr 16).toByte(), (h shr 8).toByte(), h.toByte()))
        write(byteArrayOf(8, 6, 0, 0, 0))
    }.toByteArray()
    file.outputStream().use { o ->
        o.write(byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte(), 0x0D, 0x0A, 0x1A, 0x0A))
        o.write(chunk("IHDR", ihdr))
        o.write(chunk("IDAT", compressed.toByteArray()))
        o.write(chunk("IEND", ByteArray(0)))
    }
}
