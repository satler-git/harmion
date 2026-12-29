package org.harmion.folio

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.harmion.sdk.HarmionException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ConnectionPolicyTest {
    @Test
    fun `approval background keeps authorize while normal background cancels and releases`() = runBlocking {
        val scope = CoroutineScope(Dispatchers.Default)
        val authorize = scope.launch(start = CoroutineStart.UNDISPATCHED) { awaitCancellation() }
        var releasedForeground = false
        fun background(approvalInFlight: Boolean) {
            if (backgroundStopsSession(approvalInFlight)) {
                authorize.cancel()
                releasedForeground = true
            }
        }

        // Launching the node's approval screen stops the activity briefly. The
        // pending authorize() must survive it and returning must not start a
        // second session while that approval is still in flight.
        background(approvalInFlight = true)
        assertTrue(authorize.isActive)
        assertFalse(releasedForeground)
        assertFalse(foregroundResumesSession(approvalInFlight = true))
        assertTrue(reconnectOnReturn(FolioViewModel.Status.AwaitingApproval))

        // Ordinary backgrounding keeps the lease contract: stop the loop and
        // release the node's foreground heartbeat.
        background(approvalInFlight = false)
        authorize.join()
        assertFalse(authorize.isActive)
        assertTrue(releasedForeground)
        assertTrue(foregroundResumesSession(approvalInFlight = false))
        assertTrue(
            foregroundResumesSession(approvalInFlight = false) &&
                reconnectOnReturn(FolioViewModel.Status.Ready),
        )
    }

    @Test
    fun `oauth invalid grant during the grant check routes to reapproval`() = runBlocking {
        var checks = 0
        val authorized =
            authorizedForRead(
                isAuthorized = { true },
                hasReadAllGrant = {
                    checks += 1
                    throw HarmionException("oauth_invalid_grant", "the refresh family expired")
                },
            )
        assertFalse(authorized)
        assertEquals(1, checks)
        assertTrue(requiresReapproval("oauth_invalid_grant"))
        assertTrue(requiresReapproval("not_authorized"))
        assertTrue(requiresReapproval("http_401"))
        assertTrue(requiresReapproval("reauthorize"))
        assertFalse(requiresReapproval("transport"))

        // A missing grant also enters the approval flow without an exception.
        assertFalse(authorizedForRead(isAuthorized = { true }, hasReadAllGrant = { false }))
        // An unauthorized client does not ask for permissions.
        var permissionChecks = 0
        assertFalse(
            authorizedForRead(
                isAuthorized = { false },
                hasReadAllGrant = {
                    permissionChecks += 1
                    true
                },
            ),
        )
        assertEquals(0, permissionChecks)

        // Transient failures still propagate instead of asking the owner again.
        var propagated = false
        try {
            authorizedForRead(
                isAuthorized = { true },
                hasReadAllGrant = { throw HarmionException("transport", "down") },
            )
        } catch (failure: HarmionException) {
            propagated = failure.code == "transport"
        }
        assertTrue(propagated)
    }
}
