package dev.freethinkel.commutator.android.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class SizePillTest {
    @Test
    fun thousands_read_as_k() {
        assertEquals("980", shortCount(980uL))
        assertEquals("4.1k", shortCount(4_100uL))
        assertEquals("12k", shortCount(12_368uL))
    }

    @Test
    fun a_small_side_of_the_ring_still_shows() {
        assertEquals(0.9f, addedShare(4_100uL, 72uL), 0f)
        assertEquals(0.1f, addedShare(72uL, 4_100uL), 0f)
        assertEquals(1f, addedShare(5uL, 0uL), 0f)
        assertEquals(0f, addedShare(0uL, 5uL), 0f)
    }
}
