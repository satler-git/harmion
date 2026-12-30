package org.harmion.android.approval

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ApprovalLauncherTest {
    private val nodePackage = "dev.satler.harmion"

    @Test
    fun requestingPackageMayOpenItsOwnApproval() {
        assertTrue(approvalLauncherAllowed("app.one", "app.one", nodePackage))
    }

    @Test
    fun nodeAppMayOpenApprovalFromItsAppsScreen() {
        assertTrue(approvalLauncherAllowed(nodePackage, "app.one", nodePackage))
    }

    @Test
    fun thirdPackageAndUnknownLauncherAreRejected() {
        assertFalse(approvalLauncherAllowed("app.other", "app.one", nodePackage))
        assertFalse(approvalLauncherAllowed(null, "app.one", nodePackage))
    }
}
