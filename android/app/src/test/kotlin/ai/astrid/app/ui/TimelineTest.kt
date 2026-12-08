package ai.astrid.app.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.astrid_ffi.EventRecord
import java.util.Calendar

/**
 * The audit stream is one long wall; the timeline is the same data cut at
 * midnight. These tests pin the cut, not the rendering.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class TimelineTest {

    private fun at(year: Int, month: Int, day: Int, hour: Int): Long =
        Calendar.getInstance().apply {
            clear()
            set(year, month, day, hour, 0, 0)
        }.timeInMillis / 1000

    private fun event(id: Int, seconds: Long, kind: String = "shell.ok") =
        EventRecord(id.toULong(), kind, "text $id", seconds.toULong())

    @Test
    fun todayAndYesterdayGetNamesAndOlderDaysGetDates() {
        val now = at(2026, Calendar.MARCH, 10, 12)
        val events = listOf(
            event(1, at(2026, Calendar.MARCH, 10, 9)),
            event(2, at(2026, Calendar.MARCH, 9, 23)),
            event(3, at(2026, Calendar.MARCH, 3, 8)),
        )
        val days = groupEventsByDay(events, now * 1000)
        assertEquals(listOf("Today", "Yesterday", "Mar 3"), days.map { it.label })
        assertEquals(listOf(1, 1, 1), days.map { it.events.size })
    }

    @Test
    fun aBusyDayIsOneGroupAndOrderIsPreserved() {
        val now = at(2026, Calendar.MARCH, 10, 12)
        val events = listOf(
            event(1, at(2026, Calendar.MARCH, 10, 11)),
            event(2, at(2026, Calendar.MARCH, 10, 8)),
            event(3, at(2026, Calendar.MARCH, 9, 20)),
        )
        val days = groupEventsByDay(events, now * 1000)
        assertEquals(2, days.size)
        assertEquals(2, days[0].events.size)
        assertEquals(listOf(1uL, 2uL), days[0].events.map { it.id })
    }

    @Test
    fun anEmptyStreamHasNoDays() {
        assertTrue(groupEventsByDay(emptyList(), System.currentTimeMillis()).isEmpty())
    }
}
