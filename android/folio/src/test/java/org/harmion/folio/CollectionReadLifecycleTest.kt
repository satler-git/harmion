package org.harmion.folio

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CollectionReadLifecycleTest {
    @Test
    fun `background stops collection subscriptions and foreground resumes only active readers`() =
        runBlocking {
            val scope = CoroutineScope(Dispatchers.Default)
            try {
                fun read(readers: Int, live: org.harmion.sdk.HarmionSession? = null) =
                    FolioViewModel.CollectionRead().also { read ->
                        read.readers = readers
                        read.live = live
                        read.job =
                            scope.launch(start = CoroutineStart.UNDISPATCHED) { awaitCancellation() }
                    }

                val active = read(readers = 1)
                val abandoned = read(readers = 0)
                var activeRestarts = 0
                var abandonedRestarts = 0
                active.restart = {
                    activeRestarts += 1
                    active.job = scope.launch(start = CoroutineStart.UNDISPATCHED) { awaitCancellation() }
                }
                abandoned.restart = {
                    abandonedRestarts += 1
                    abandoned.job = scope.launch(start = CoroutineStart.UNDISPATCHED) { awaitCancellation() }
                }

                stopCollectionReads(listOf(active, abandoned))
                assertFalse(active.job?.isActive == true)
                assertFalse(abandoned.job?.isActive == true)
                active.job?.join()
                abandoned.job?.join()

                // The session still matches (both null in this unit harness);
                // only the reader count matters for restart.
                resumeCollectionReads(listOf(active, abandoned), session = null)
                assertEquals(1, activeRestarts)
                assertEquals(0, abandonedRestarts)
                assertTrue(active.job?.isActive == true)
                assertFalse(abandoned.job?.isActive == true)
            } finally {
                scope.cancel()
            }
        }

}
