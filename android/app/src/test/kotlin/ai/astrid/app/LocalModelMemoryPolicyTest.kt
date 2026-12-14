package ai.astrid.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * Issue #11: the policy that decides when the on-device weights go back —
 * pinned here so the APK cannot ship a different one than was reviewed.
 */
class LocalModelMemoryPolicyTest {
    @Test
    fun foregroundPressureOnlySurrendersAtTheDesperateLevels() {
        // Running levels below critical: the user is watching the app, and
        // a reload costs a ~10 s first reply, so the weights stay.
        assertFalse(
            LocalModelMemoryPolicy.unloadOnTrim(
                android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE
            )
        )
        assertFalse(
            LocalModelMemoryPolicy.unloadOnTrim(
                android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW
            )
        )
        // Critical, and everything the system can say to a hidden or cached
        // process: the weights go.
        assertTrue(
            LocalModelMemoryPolicy.unloadOnTrim(
                android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL
            )
        )
        assertTrue(
            LocalModelMemoryPolicy.unloadOnTrim(
                android.content.ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN
            )
        )
        assertTrue(
            LocalModelMemoryPolicy.unloadOnTrim(
                android.content.ComponentCallbacks2.TRIM_MEMORY_BACKGROUND
            )
        )
        assertTrue(
            LocalModelMemoryPolicy.unloadOnTrim(
                android.content.ComponentCallbacks2.TRIM_MEMORY_MODERATE
            )
        )
        assertTrue(
            LocalModelMemoryPolicy.unloadOnTrim(
                android.content.ComponentCallbacks2.TRIM_MEMORY_COMPLETE
            )
        )
        // Unknown future levels: stay quiet rather than guess.
        assertFalse(LocalModelMemoryPolicy.unloadOnTrim(0))
        assertFalse(LocalModelMemoryPolicy.unloadOnTrim(-1))
    }

    @Test
    fun aHiddenUiAlwaysSurrendersTheWeights() {
        // The field report's process outlived the swipe by five minutes
        // with the model resident; onStop must always release.
        assertTrue(LocalModelMemoryPolicy.unloadOnUiHidden())
    }

    @Test
    fun theUnloadEventNameIsStableForTheNextFieldReport() {
        assertEquals("local.model.unloaded", LocalModelMemoryPolicy.UNLOAD_EVENT)
    }
}
