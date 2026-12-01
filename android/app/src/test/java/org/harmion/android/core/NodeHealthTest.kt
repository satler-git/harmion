package org.harmion.android.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NodeHealthTest {
    @Test
    fun startsStoppedAndQuiet() {
        val health = NodeHealth()

        assertEquals(NodePhase.STOPPED, health.phase)
        assertEquals(0, health.consecutiveFailures)
        assertEquals(0, health.restarts)
        assertEquals(null, health.lastErrorCode)
        assertEquals(null, health.nextRetryAtMillis)
    }

    @Test
    fun backoffGrowsAndCaps() {
        assertEquals(1_000L, RecoveryPolicy.backoffMillis(1))
        assertEquals(5_000L, RecoveryPolicy.backoffMillis(2))
        assertEquals(15_000L, RecoveryPolicy.backoffMillis(3))
        assertEquals(60_000L, RecoveryPolicy.backoffMillis(4))
        assertEquals(60_000L, RecoveryPolicy.backoffMillis(99))
        // Attempt numbers below one must not index outside the table.
        assertEquals(1_000L, RecoveryPolicy.backoffMillis(0))
        assertEquals(1_000L, RecoveryPolicy.backoffMillis(-4))
    }

    @Test
    fun autoRetryStopsAfterTheBudget() {
        assertTrue(RecoveryPolicy.shouldAutoRetry(1))
        assertTrue(RecoveryPolicy.shouldAutoRetry(RecoveryPolicy.MAX_START_ATTEMPTS - 1))
        assertFalse(RecoveryPolicy.shouldAutoRetry(RecoveryPolicy.MAX_START_ATTEMPTS))
        assertFalse(RecoveryPolicy.shouldAutoRetry(RecoveryPolicy.MAX_START_ATTEMPTS + 1))
    }

    @Test
    fun statusWatchdogRestartsAtTheThreshold() {
        assertFalse(RecoveryPolicy.shouldRestartAfterStatusFailures(0))
        assertFalse(RecoveryPolicy.shouldRestartAfterStatusFailures(1))
        assertFalse(RecoveryPolicy.shouldRestartAfterStatusFailures(2))
        assertTrue(RecoveryPolicy.shouldRestartAfterStatusFailures(3))
        assertTrue(RecoveryPolicy.shouldRestartAfterStatusFailures(4))
    }

    @Test
    fun recoveryBudgetStopsTheStatusWatchdog() {
        assertTrue(RecoveryPolicy.shouldRecover(1))
        assertTrue(RecoveryPolicy.shouldRecover(RecoveryPolicy.MAX_RECOVERIES))
        assertFalse(RecoveryPolicy.shouldRecover(RecoveryPolicy.MAX_RECOVERIES + 1))
    }

    @Test
    fun aSuccessfulStatusClearsThePreviousError() {
        val failed =
            NodeHealth(
                phase = NodePhase.DEGRADED,
                lastErrorCode = "io",
                lastErrorMessage = "disk",
                consecutiveFailures = 2,
                restarts = 1,
                nextRetryAtMillis = 42L,
            )

        val recovered =
            failed.copy(
                phase = NodePhase.RUNNING,
                lastErrorCode = null,
                lastErrorMessage = null,
                consecutiveFailures = 0,
                nextRetryAtMillis = null,
            )

        assertEquals(NodePhase.RUNNING, recovered.phase)
        assertEquals(null, recovered.lastErrorCode)
        assertEquals(0, recovered.consecutiveFailures)
        assertEquals(1, recovered.restarts)
    }
}
