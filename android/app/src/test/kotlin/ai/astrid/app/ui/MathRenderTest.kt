package ai.astrid.app.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/**
 * Renders the answer from the bug report — the one that showed `\(f(x) = …\)`
 * and `\[ \boxed{4} \]` as literal text — and checks that no LaTeX survives on
 * screen. Writes the frame to `build/screenshots/math.png` for visual review.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w412dp-h915dp-xhdpi")
class MathRenderTest {

    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val answer = """
        Using L'Hôpital's rule:

        Let \(f(x) = x^2 - 4\) and \(g(x) = x - 2\).

        1. Check the form as \(x \to 2\):
        - \(f(2) = 4 - 4 = 0\)
        - \(g(2) = 2 - 2 = 0\)
        - So \(\frac{f(x)}{g(x)}\) is \(\frac{0}{0}\) indeterminate.

        2. Differentiate numerator and denominator:
        - \(f'(x) = 2x\)
        - \(g'(x) = 1\)

        3. Evaluate the new limit:
        \[ \lim_{x \to 2} \frac{2x}{1} = 2(2) = 4 \]
        \[ \boxed{4} \]
    """.trimIndent()

    private fun render(content: @Composable () -> Unit) {
        compose.setContent {
            Column(
                Modifier
                    .fillMaxSize()
                    .background(Bg)
                    .verticalScroll(rememberScrollState())
                    .padding(16.dp)
            ) { content() }
        }
        compose.waitForIdle()
    }

    private fun shot(name: String) {
        val view = compose.activity.window.decorView
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(bitmap))
        val out = File("build/screenshots").apply { mkdirs() }
        File(out, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Test
    fun theReportedAnswerRendersWithoutLiteralLatex() {
        render { MarkdownText(answer) }
        compose.onNodeWithText("Using L'Hôpital's rule:", substring = true).assertExists()
        shot("math")

        // Nothing on screen may still carry a TeX marker.
        listOf("\\(", "\\frac", "\\boxed", "\\[").forEach { marker ->
            val found = compose.onAllNodesWithText(marker, substring = true).fetchSemanticsNodes()
            assertTrue("raw $marker still on screen", found.isEmpty())
        }
    }

    @Test
    fun displayMathStandsOnItsOwnLine() {
        render { MarkdownText("Before\n\n\\[ \\boxed{4} \\]\n\nAfter") }
        compose.onNodeWithText("Before").assertExists()
        compose.onNodeWithText("After").assertExists()
        shot("math-block")
    }
}
