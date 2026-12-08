package ai.astrid.app.ui

import android.graphics.Bitmap
import androidx.compose.animation.core.withInfiniteAnimationFrameNanos
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlin.random.Random

/**
 * Astrid's face: a dithered pixel creature that says what the agent is doing.
 *
 * One state machine drives everything — every state is a set of target
 * parameters (eyes, brows, mouth, squash, glow), and the live parameters ease
 * toward the target, so no transition ever cuts. Idle life (blinks, saccades,
 * breathing) runs on a seeded clock so it never repeats on a fixed beat.
 *
 * The drawing is pure: parameters plus time in, an ARGB pixel buffer out.
 * `AvatarTest` asserts pixels; `AvatarView` scales the buffer with
 * nearest-neighbour filtering so it stays pixel art on any density.
 */
enum class AvatarState {
    /** Nothing happening: calm, blinking, looking around. */
    IDLE,

    /** The composer has focus or the user just touched the avatar. */
    ACTIVE,

    /** A pointer is over it (mouse, stylus, DeX). */
    HOVER,

    /** A turn started and no token has arrived yet. */
    THINKING,

    /** A tool is running. */
    WORKING,

    /** Answer deltas are arriving. */
    SPEAKING,

    /** The agent is blocked on the user: an approval or a question. */
    ALERT,

    /** A turn just finished. */
    SUCCESS,

    /** The last turn failed. */
    ERROR,
}

/** Every visible channel, continuous so it can be eased. */
data class AvatarParams(
    /** 0 = closed, 1 = normal, above 1 = wide. */
    val eyeOpen: Float = 1f,
    /** -1 left .. 1 right. */
    val lookX: Float = 0f,
    /** -1 up .. 1 down. */
    val lookY: Float = 0f,
    /** -1 furrowed .. 1 raised. */
    val brow: Float = 0f,
    /** -1 frown .. 1 smile. */
    val mouth: Float = 0f,
    /** 0 closed .. 1 open. */
    val mouthOpen: Float = 0f,
    /** -1 flat .. 1 tall. */
    val squash: Float = 0f,
    /** 0..1 orbiting light. */
    val glow: Float = 0f,
    /** 0..1 sparkles. */
    val sparkle: Float = 0f,
    /** 0..1 swaps the body to the accent colour. */
    val accentBody: Float = 0f,
    /** 0..1 turns the eyes into happy arcs. */
    val happyEyes: Float = 0f,
    /** 0..1 turns the eyes into crosses. */
    val crossEyes: Float = 0f,
    /** 0..1 three dots above the head: "still thinking". */
    val dots: Float = 0f,
    /** Radians, small head tilt. */
    val tilt: Float = 0f,
)

/** The five colours the creature is drawn from. */
data class AvatarPalette(
    val body: Int,
    val bodyDim: Int,
    val eye: Int,
    val accent: Int,
    val glow: Int,
)

fun avatarPalette(body: Color, eye: Color, accent: Color, glow: Color) = AvatarPalette(
    body = body.toArgb(),
    bodyDim = body.copy(alpha = 0.55f).toArgb(),
    eye = eye.toArgb(),
    accent = accent.toArgb(),
    glow = glow.toArgb(),
)

private fun targetFor(state: AvatarState): AvatarParams = when (state) {
    AvatarState.IDLE -> AvatarParams(eyeOpen = 1f, mouth = 0.15f)
    AvatarState.ACTIVE -> AvatarParams(eyeOpen = 1.25f, mouth = 0.5f, brow = 0.3f)
    AvatarState.HOVER -> AvatarParams(eyeOpen = 1.32f, mouth = 0.7f, brow = 0.45f, accentBody = 1f, glow = 0.4f)
    AvatarState.THINKING -> AvatarParams(eyeOpen = 0.62f, lookX = -0.55f, lookY = -0.5f, mouth = -0.1f, glow = 0.5f, dots = 1f)
    AvatarState.WORKING -> AvatarParams(eyeOpen = 0.55f, lookX = 0.35f, lookY = 0.15f, brow = -0.5f, mouth = -0.25f, glow = 1f, accentBody = 0.35f)
    AvatarState.SPEAKING -> AvatarParams(eyeOpen = 1f, mouth = 0.45f, mouthOpen = 0.5f, glow = 0.25f)
    AvatarState.ALERT -> AvatarParams(eyeOpen = 1.5f, brow = 1f, mouth = 0f, mouthOpen = 0.25f, glow = 0.8f, accentBody = 0.5f)
    AvatarState.SUCCESS -> AvatarParams(eyeOpen = 1f, happyEyes = 1f, mouth = 1f, sparkle = 1f, glow = 0.4f, accentBody = 0.6f)
    AvatarState.ERROR -> AvatarParams(eyeOpen = 0.5f, crossEyes = 1f, brow = -0.8f, mouth = -0.9f, glow = 0f)
}

/**
 * The animation state machine. Feed it [setState] and [tick]; read [params].
 * Nothing here touches Compose, so the behaviour is unit-testable.
 */
private const val BLINK_MS = 150f

class AvatarMachine(seed: Long = 0xA57D1D) {
    private val rng = Random(seed)

    var state: AvatarState = AvatarState.IDLE
        private set

    var params: AvatarParams = targetFor(AvatarState.IDLE)
        private set

    private var target = targetFor(AvatarState.IDLE)
    var timeMs = 0f
        private set
    private var blinkInMs = 2600f
    private var blinkLeftMs = 0f
    private var saccadeInMs = 3200f
    private var lookTargetX = 0f
    private var lookTargetY = 0f
    private var pokeMs = 0f

    /** Switch state. Re-entering the current state is a no-op, so it cannot twitch. */
    fun setState(next: AvatarState) {
        if (next == state) return
        state = next
        target = targetFor(next)
        // Leaving idle resets the idle timers so the creature does not blink
        // the instant it comes back.
        blinkInMs = 1800f + rng.nextFloat() * 2200f
        saccadeInMs = 2000f + rng.nextFloat() * 2400f
    }

    /** The user poked it: a quick squash and a blink. */
    fun poke() {
        pokeMs = 260f
        blinkLeftMs = 90f
    }

    /** Jump straight to the target pose — used when motion is disabled. */
    fun settle() {
        params = target
    }

    fun tick(dtMs: Float) {
        timeMs += dtMs
        pokeMs = (pokeMs - dtMs).coerceAtLeast(0f)

        val idle = state == AvatarState.IDLE || state == AvatarState.ACTIVE || state == AvatarState.HOVER
        if (idle) {
            blinkInMs -= dtMs
            if (blinkInMs <= 0f) {
                blinkLeftMs = BLINK_MS
                blinkInMs = 2400f + rng.nextFloat() * 4200f
            }
            saccadeInMs -= dtMs
            if (saccadeInMs <= 0f) {
                lookTargetX = (rng.nextFloat() * 2f - 1f) * 0.7f
                lookTargetY = (rng.nextFloat() * 2f - 1f) * 0.4f
                saccadeInMs = 1900f + rng.nextFloat() * 3200f
            }
        }
        blinkLeftMs = (blinkLeftMs - dtMs).coerceAtLeast(0f)
        // A blink is a snap, not a fade: sine-shaped close and reopen over
        // BLINK_MS, applied straight to the eyes so the smoothing cannot
        // flatten it into a squint.
        val blinking = blinkLeftMs > 0f
        val blinkCurve = if (blinking) {
            sin((1f - blinkLeftMs / BLINK_MS).coerceIn(0f, 1f) * Math.PI.toFloat())
        } else 0f

        val breathe = sin(timeMs / 1000f * 1.7f) * 0.05f
        val speaking = if (state == AvatarState.SPEAKING) {
            // Syllables, not a metronome: two detuned waves make an irregular
            // mouth rhythm that never lands on the same beat twice.
            val s = (sin(timeMs / 1000f * 11f) + sin(timeMs / 1000f * 7.3f + 1.1f)) * 0.5f
            (0.5f + 0.5f * s).coerceIn(0f, 1f)
        } else 0f
        val orbit = if (target.glow > 0f) {
            val speed = when (state) {
                AvatarState.WORKING -> 2.6f
                AvatarState.THINKING -> 1.1f
                AvatarState.ALERT -> 3.2f
                else -> 0.8f
            }
            sin(timeMs / 1000f * speed)
        } else 0f

        val wanted = target.copy(
            eyeOpen = if (blinkLeftMs > 0f) 0.06f else target.eyeOpen * (1f + breathe * 0.2f),
            lookX = if (idle) lookTargetX else target.lookX,
            lookY = if (idle) lookTargetY else target.lookY,
            mouthOpen = if (state == AvatarState.SPEAKING) speaking else target.mouthOpen,
            squash = target.squash + breathe + if (pokeMs > 0f) -0.25f * (pokeMs / 260f) else 0f,
            glow = target.glow * (0.75f + 0.25f * orbit),
            sparkle = target.sparkle * (0.6f + 0.4f * abs(orbit)),
        )
        val eased = ease(params, wanted, dtMs)
        params = if (blinking) eased.copy(eyeOpen = target.eyeOpen * (1f - blinkCurve)) else eased
    }

    /** Exponential smoothing: frame-rate independent, and it never overshoots. */
    private fun ease(from: AvatarParams, to: AvatarParams, dtMs: Float): AvatarParams {
        val k = 1f - exp(-dtMs / 85f)
        fun f(a: Float, b: Float) = a + (b - a) * k
        return AvatarParams(
            eyeOpen = f(from.eyeOpen, to.eyeOpen),
            lookX = f(from.lookX, to.lookX),
            lookY = f(from.lookY, to.lookY),
            brow = f(from.brow, to.brow),
            mouth = f(from.mouth, to.mouth),
            mouthOpen = f(from.mouthOpen, to.mouthOpen),
            squash = f(from.squash, to.squash),
            glow = f(from.glow, to.glow),
            sparkle = f(from.sparkle, to.sparkle),
            accentBody = f(from.accentBody, to.accentBody),
            happyEyes = f(from.happyEyes, to.happyEyes),
            crossEyes = f(from.crossEyes, to.crossEyes),
            dots = f(from.dots, to.dots),
            tilt = f(from.tilt, to.tilt),
        )
    }
}

// ---------------------------------------------------------------------------
// Pixel drawing
// ---------------------------------------------------------------------------

const val AVATAR_GRID = 24

/**
 * Paint the creature into a [AVATAR_GRID]² ARGB buffer. 0 is transparent.
 * Pure: same params and time, same pixels.
 */
fun renderAvatar(
    p: AvatarParams,
    timeMs: Float,
    palette: AvatarPalette,
    grid: Int = AVATAR_GRID,
): IntArray {
    val px = IntArray(grid * grid)
    val c = (grid - 1) / 2f
    // The body leaves a margin so the orbit and sparkles have room to live
    // outside the silhouette instead of being clipped by the grid edge.
    val r = grid / 2f - 3.2f
    val tilt = sin(p.tilt) * 0.6f

    fun put(x: Int, y: Int, color: Int) {
        if (x in 0 until grid && y in 0 until grid) px[y * grid + x] = color
    }

    fun mix(a: Int, b: Int, t: Float): Int {
        val k = t.coerceIn(0f, 1f)
        fun ch(shift: Int) =
            (((a shr shift) and 0xFF) * (1 - k) + ((b shr shift) and 0xFF) * k).toInt()
        return (0xFF shl 24) or (ch(16) shl 16) or (ch(8) shl 8) or ch(0)
    }

    // Body: a superellipse — square-ish with soft corners, like the reference.
    // The fill is a 2x2 checkerboard, chunky enough to read at 22dp.
    for (y in 0 until grid) {
        for (x in 0 until grid) {
            val dx = (x - c) / r
            val dy = (y - c - tilt * 0.5f) / r
            if (abs(dx).pow(4) + abs(dy).pow(4) <= 1f) {
                val light = ((x / 2) + (y / 2)) % 2 == 0
                val base = if (light) palette.body else palette.bodyDim
                put(x, y, mix(base, if (light) palette.accent else mix(palette.accent, palette.bodyDim, 0.35f), p.accentBody))
            }
        }
    }

    // Eyes: 4 wide, 3-4 tall, with a highlight pixel. Openness squashes them
    // to a bar on a blink; above 1.15 they widen instead.
    val eyeY = c - 1.6f + p.lookY * 1.2f
    val eyeHeight = (1f + 2.8f * p.eyeOpen).coerceIn(1f, 5f).roundToInt()
    val eyeWidth = 4
    val shiftX = (p.lookX * 1.6f).roundToInt()
    val eyeXs = listOf(c - 4.3f, c + 1.3f)
    eyeXs.forEach { ex ->
        val x0 = (ex + shiftX).roundToInt()
        val y0 = (eyeY - eyeHeight / 2f).roundToInt()
        if (p.crossEyes > 0.5f) {
            for (i in 0 until 4) {
                put(x0 + i, y0 + i, palette.eye)
                put(x0 + 3 - i, y0 + i, palette.eye)
            }
        } else if (p.happyEyes > 0.5f) {
            // ^ ^ : a four-pixel arc, corners up.
            put(x0, y0 + 2, palette.eye)
            put(x0 + 1, y0 + 1, palette.eye)
            put(x0 + 2, y0 + 1, palette.eye)
            put(x0 + 3, y0 + 2, palette.eye)
        } else {
            for (h in 0 until eyeHeight) {
                for (w in 0 until eyeWidth) put(x0 + w, y0 + h, palette.eye)
            }
            if (eyeHeight >= 4) {
                // One lit pixel: the eye is a screen, not a hole.
                put(x0 + 1, y0 + 1, palette.glow)
            }
        }
    }

    // Brows, only when they carry a feeling — at this size a faint one is noise.
    if (abs(p.brow) > 0.45f) {
        val by = (eyeY - 4.4f - p.brow * 1.3f).roundToInt()
        eyeXs.forEach { ex ->
            val x0 = (ex + shiftX).roundToInt()
            for (i in 0 until 4) {
                val dy = if (p.brow < 0) (if (i < 2) 1 else 0) else (if (i >= 2) -1 else 0)
                put(x0 + i, by + dy, palette.eye)
            }
        }
    }

    // Mouth: a six-pixel, two-pixel-thick arc. Positive is a smile.
    val mouthY = (c + 3.2f).roundToInt()
    for (i in -2..2) {
        val curve = p.mouth * (1f - (i * i) / 4f) * 1.3f
        put(c.roundToInt() + i, mouthY + curve.roundToInt(), palette.eye)
    }
    if (p.mouthOpen > 0.25f) {
        val h = (1f + p.mouthOpen * 2f).roundToInt()
        for (h2 in 1..h) {
            for (w in -1..1) put(c.roundToInt() + w, mouthY + h2, palette.eye)
        }
    }

    // Orbit: one lit satellite (plus a dimmer tail) circling the head while
    // it works. At 22dp a single moving dot reads as motion; a ring of dashes
    // reads as dust.
    if (p.glow > 0.05f) {
        val radius = r + 1.5f
        val spin = timeMs / 700f
        listOf(0f to 2, -0.55f to 1).forEach { (lag, size) ->
            val a = spin + lag
            val x = (c + cos(a) * radius).roundToInt()
            val y = (c + sin(a) * radius * 0.94f).roundToInt()
            for (dy in 0 until size) for (dx in 0 until size) put(x + dx, y + dy, palette.glow)
        }
    }

    // Three dots above the head: the universal "thinking" mark.
    if (p.dots > 0.25f) {
        val dy = (1f + (1f - p.dots) * 2f).roundToInt()
        listOf(-4 to dy + 1, -1 to dy, 2 to dy + 1).forEachIndexed { k, (dx, y) ->
            if (p.dots > 0.4f + k * 0.1f) {
                put(c.roundToInt() + dx, y, palette.glow)
                put(c.roundToInt() + dx + 1, y, palette.glow)
                put(c.roundToInt() + dx, y + 1, palette.glow)
                put(c.roundToInt() + dx + 1, y + 1, palette.glow)
            }
        }
    }

    // Sparkles: a four-point star, for the moment a turn lands.
    if (p.sparkle > 0.3f) {
        val spots = listOf(2 to 3, grid - 4 to 4, 3 to grid - 5)
        spots.forEachIndexed { index, (sx, sy) ->
            if (p.sparkle > 0.4f + index * 0.15f) {
                put(sx, sy, palette.glow)
                put(sx - 1, sy, palette.glow)
                put(sx + 1, sy, palette.glow)
                put(sx, sy - 1, palette.glow)
                put(sx, sy + 1, palette.glow)
            }
        }
    }

    return px
}

private fun IntArray.toImage(grid: Int): ImageBitmap =
    Bitmap.createBitmap(this, grid, grid, Bitmap.Config.ARGB_8888).asImageBitmap()

/** Disable the clock in screenshots; the avatar then holds its pose. */
val LocalAvatarAnimations = staticCompositionLocalOf { true }

/**
 * An endless frame loop never lets `waitForIdle` settle, so the clock stays
 * off under Robolectric. Tests drive [AvatarMachine] directly instead.
 */
private val runningUnderTest = android.os.Build.FINGERPRINT == "robolectric"

/**
 * The header avatar plus its word. A pointer over it wakes it up and it leans
 * toward the cursor; a tap pokes it. Touch devices have no hover, so a press
 * plays the same reaction.
 */
@Composable
fun AvatarPill(
    state: AvatarState,
    label: String,
    modifier: Modifier = Modifier,
    diameter: Dp = 24.dp,
) {
    val machine = remember { AvatarMachine() }
    val current = androidx.compose.runtime.rememberUpdatedState(state)
    val params: MutableState<AvatarParams> = remember { mutableStateOf(machine.params) }
    val animated = LocalAvatarAnimations.current && !runningUnderTest

    LaunchedEffect(state) {
        machine.setState(state)
        if (!animated) {
            machine.settle()
            params.value = machine.params
        }
    }
    if (animated) {
        LaunchedEffect(Unit) {
            var last = 0L
            // withInfiniteAnimationFrameNanos respects the platform's
            // infinite-animation policy, so the test clock never stalls on it.
            while (true) {
                withInfiniteAnimationFrameNanos { now ->
                    val dt = if (last == 0L) 16f else ((now - last) / 1_000_000f).coerceAtMost(64f)
                    last = now
                    machine.tick(dt)
                    params.value = machine.params
                }
            }
        }
    }

    val palette = avatarPalette(TextPrimary, Bg, AccentOrange, AccentOrange)
    val tint = when (state) {
        AvatarState.WORKING, AvatarState.SUCCESS -> AccentGreen
        AvatarState.ERROR -> Color(0xFFF87171)
        AvatarState.ALERT -> AccentOrange
        AvatarState.THINKING, AvatarState.SPEAKING -> AccentOrange
        else -> AccentSlate
    }
    Box(
        modifier
            .clip(RoundedCornerShape(999.dp))
            .background(tinted(tint))
            .border(1.dp, tint.copy(alpha = 0.35f), RoundedCornerShape(999.dp))
            .height(diameter + 12.dp)
            .padding(horizontal = 9.dp)
            .testTag("header/avatar")
            .semantics { contentDescription = "Astrid is $label" }
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        val event = awaitPointerEvent()
                        when (event.type) {
                            // Pointer devices hover; a touchscreen has no hover,
                            // so press-and-hold leans in the same way and a tap
                            // still pokes.
                            PointerEventType.Enter -> machine.setState(AvatarState.HOVER)
                            PointerEventType.Exit -> machine.setState(current.value)
                            PointerEventType.Press -> {
                                machine.poke()
                                machine.setState(AvatarState.HOVER)
                            }
                            PointerEventType.Release -> machine.setState(current.value)
                        }
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(7.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val grid = AVATAR_GRID
            val image = remember(params.value, palette) {
                renderAvatar(params.value, machine.timeMs, palette, grid).toImage(grid)
            }
            Canvas(Modifier.size(diameter)) {
                drawImage(
                    image = image,
                    dstSize = IntSize(size.width.roundToInt(), size.height.roundToInt()),
                    filterQuality = FilterQuality.None,
                )
            }
            KitText(label, tint, 11, FontWeight.Bold, modifier = Modifier.testTag("header/state"))
        }
    }
}
