package org.harmion.android.core

import org.junit.Assert.assertEquals
import org.junit.Test

class SyncWorkerPolicyTest {
    private fun decide(
        initialized: Boolean = true,
        permitted: Boolean = true,
        started: Boolean = true,
        errorCode: String? = null,
        attempt: Int = 0,
    ) = SyncWorkerPolicy.decide(initialized, permitted, started, errorCode, attempt)

    @Test
    fun anUninitializedOrBlockedNodeIsNotAFailure() {
        assertEquals(SyncWorkerOutcome.SUCCESS, decide(initialized = false, started = false))
        assertEquals(SyncWorkerOutcome.SUCCESS, decide(permitted = false, started = false))
    }

    @Test
    fun aNodeThatCannotStartIsRetriedWithABudget() {
        assertEquals(SyncWorkerOutcome.RETRY, decide(started = false, attempt = 0))
        assertEquals(SyncWorkerOutcome.RETRY, decide(started = false, attempt = 3))
        assertEquals(SyncWorkerOutcome.FAILURE, decide(started = false, attempt = 4))
    }

    @Test
    fun aSuccessfulRoundNeedsNoRetry() {
        assertEquals(SyncWorkerOutcome.SUCCESS, decide())
    }

    @Test
    fun transientNativeFailuresAreRetried() {
        assertEquals(SyncWorkerOutcome.RETRY, decide(errorCode = "io", attempt = 0))
        assertEquals(SyncWorkerOutcome.RETRY, decide(errorCode = "unknown_handle", attempt = 2))
        assertEquals(SyncWorkerOutcome.FAILURE, decide(errorCode = "io", attempt = 4))
    }

    @Test
    fun permanentFailuresStopTheWorker() {
        assertEquals(SyncWorkerOutcome.FAILURE, decide(errorCode = "invalid_options"))
        assertEquals(SyncWorkerOutcome.FAILURE, decide(errorCode = "membership"))
        assertEquals(SyncWorkerOutcome.FAILURE, decide(errorCode = "unexpected"))
    }
}
