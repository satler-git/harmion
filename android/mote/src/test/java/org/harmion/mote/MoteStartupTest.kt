package org.harmion.mote

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MoteStartupTest {
    @Test
    fun onlyApprovalReplacesTheHome() {
        assertTrue(blocksHomeForConnection(MoteConnection.NeedsApproval))
        assertTrue(blocksHomeForConnection(MoteConnection.Approving))
        assertFalse(blocksHomeForConnection(MoteConnection.Loading))
        assertFalse(blocksHomeForConnection(MoteConnection.Ready))
        assertFalse(blocksHomeForConnection(MoteConnection.Unavailable))
        assertFalse(blocksHomeForConnection(MoteConnection.Failed))
    }
}
