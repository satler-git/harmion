package org.harmion.android.approval

import java.util.UUID
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ApprovalRegistryTest {
    private fun connection() = UUID.randomUUID().toString()

    @Test
    fun oneConnectionReusesItsToken() {
        val connection = connection()
        val first = ApprovalRegistry.register(connection, 7101, "app.one", "cert-one")
        val second = ApprovalRegistry.register(connection, 7101, "app.one", "cert-one")

        assertNotNull(first)
        assertEquals(first?.token, second?.token)
    }

    @Test
    fun anAppKeepsOnlyOnePendingApproval() {
        val uid = 7102
        val first = ApprovalRegistry.register(connection(), uid, "app.two", "cert-two")
        val second = ApprovalRegistry.register(connection(), uid, "app.two", "cert-two")

        assertNotNull(second)
        assertNull(ApprovalRegistry.peek(first!!.token))
    }

    @Test
    fun approvalIsBoundToTheVerifiedCaller() {
        val connection = connection()
        ApprovalRegistry.rememberApproved(connection, 7103, "app.three", "cert-three")

        assertFalse(ApprovalRegistry.takeApproved(connection, 7104, "app.three", "cert-three"))
        assertTrue(ApprovalRegistry.takeApproved(connection, 7103, "app.three", "cert-three"))
        assertFalse(ApprovalRegistry.takeApproved(connection, 7103, "app.three", "cert-three"))
    }
}
